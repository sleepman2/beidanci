//! 离线语音的串行会话、缓存与空闲释放。
pub(crate) mod pack;
mod pronunciation;
mod runtime;
mod wave;

pub(crate) use pack::{inspect, Pack};

use std::{
    collections::VecDeque,
    sync::{Arc, Mutex, MutexGuard},
    time::Duration,
};

use tokio::{
    sync::{Mutex as AsyncMutex, Notify},
    time::{sleep_until, Instant},
};

use self::{pronunciation::Pronunciation, runtime::CpuSession};

/// 第一版固定模型最多接受 510 个音素 ID，包含边界符。
const MAX_TOKENS: usize = 510;
/// Eleanor 每个输入长度对应一行 256 维风格向量。
const STYLE_WIDTH: usize = 256;
/// 按写入顺序保留最近 32 段音频。
const CACHE_ENTRIES: usize = 32;
/// 本地学习缓存最多保存 2 MiB 的 WAV 数据。
const CACHE_BYTES: usize = 2 * 1024 * 1024;
/// 最后一次访问后保留会话 30 秒，以便短时间内切换单词。
const IDLE: Duration = Duration::from_secs(30);
/// 设置或组件变化使正在等待的旧请求失效。
const STALE: &str = "语音设置或本地语音组件已变化，请重新发音。";
/// 进程内共用会话与学习缓存。
static ENGINE: Engine = Engine::new();

#[cfg(test)]
mod tests;

/// 固定资源的版本和音色共同标识同一套权重、词典及发音规则。
#[derive(Clone, Copy, PartialEq, Eq)]
struct PackIdentity {
    /// 固定摘要清单所对应的语音包版本。
    version: &'static str,
    /// 首版只有 Eleanor，键仍携带实际音色。
    voice: &'static str,
}

/// 用确定性的发音入口查找已经合成的波形，命中时无需解析音素。
#[derive(PartialEq, Eq)]
struct Key {
    /// 唯一确定权重、词典、词表及声线的语音包。
    pack: PackIdentity,
    /// 保存设置后的版本，阻止复用旧配置的结果。
    revision: u64,
    /// 已去除外侧空白的文本。保留大小写与标点供发音规则处理。
    text: String,
    /// 与上面的文本一起确定消歧和分段，保留此项以区分同形异音。
    hint: Option<String>,
    /// 实际传给 Pico 的 f32 语速位表示。
    speed: u32,
}

/// 仅保存无锁等待也能读到的轻量状态。
struct State {
    /// 最近一次观察到的可用组件。
    pack: Option<PackIdentity>,
    /// 组件或设置变化时递增，拦截在途写入。
    generation: u64,
    /// 保存成功后允许派发的最早版本，拦截延迟到达的旧请求。
    min_revision: u64,
    /// 缓存按写入顺序轮转，读取不改变顺序。
    cache: VecDeque<(Key, Arc<Vec<u8>>)>,
    /// 有值表示唯一释放任务已启动，保存该任务的最新截止时间。
    idle_until: Option<Instant>,
}

impl State {
    /// 轻量命中时刷新空闲期限，复制 WAV 的工作可在释放锁后完成。
    fn read(&mut self, key: &Key, preview: bool) -> Option<Arc<Vec<u8>>> {
        if preview {
            return None;
        }
        let audio = Arc::clone(&self.cache.iter().find(|(k, _)| k == key)?.1);
        self.idle_until = Some(Instant::now() + IDLE);
        Some(audio)
    }

    /// 按最早写入次序淘汰，且超限单项可直接播放。
    fn store(&mut self, key: Key, audio: Arc<Vec<u8>>) {
        if audio.len() > CACHE_BYTES {
            return;
        }
        let mut bytes = self.cache.iter().map(|(_, data)| data.len()).sum::<usize>() + audio.len();
        self.cache.push_back((key, audio));
        while self.cache.len() > CACHE_ENTRIES || bytes > CACHE_BYTES {
            if let Some((_, removed)) = self.cache.pop_front() {
                bytes -= removed.len();
            }
        }
    }
}

/// 会话等待可以取消。缓存另用短锁，从不排在模型加载或推理之后。
struct Engine {
    /// 每一代最多一个模型会话，原生调用只发生在阻塞线程中。
    session: AsyncMutex<Option<(u64, Voice)>>,
    /// 状态与 WAV 索引的临界区不持有原生会话操作。
    state: Mutex<State>,
    /// 配置变化请求立即检查过期会话。
    wake: Notify,
}

impl Engine {
    /// 建立尚未加载组件的独立引擎状态。
    const fn new() -> Self {
        Self {
            session: AsyncMutex::const_new(None),
            state: Mutex::new(State {
                pack: None,
                generation: 0,
                min_revision: 0,
                cache: VecDeque::new(),
                idle_until: None,
            }),
            wake: Notify::const_new(),
        }
    }

    /// 获取缓存状态，保持同步临界区外无借用。
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|error| error.into_inner())
    }

    /// 清除旧缓存，唤醒已有的释放任务。调用者可在数据库临界区内执行。
    fn reset(&self, state: &mut State) {
        state.generation += 1;
        state.cache.clear();
        if state.idle_until.is_some() {
            state.idle_until = Some(Instant::now());
            self.wake.notify_one();
        }
    }

    /// 失效时优先返回配置变化，避免新旧模型结果混用。
    fn check_generation(&self, generation: u64) -> Result<(), String> {
        if self.state().generation != generation {
            return Err(STALE.into());
        }
        Ok(())
    }

    /// 等待会话空闲。取得会话锁后重新检查期限，保留最近使用的会话。
    async fn release_idle(&'static self) {
        loop {
            let Some(deadline) = self.state().idle_until else {
                return;
            };
            tokio::select! {
                _ = self.wake.notified() => continue,
                _ = sleep_until(deadline) => {}
            }
            let mut session = self.session.lock().await;
            let voice = {
                let mut state = self.state();
                if state.idle_until.is_some_and(|until| until > Instant::now()) {
                    continue;
                }
                state.idle_until = None;
                state.cache.clear();
                session.take()
            };
            if let Some(voice) = voice {
                // 原生资源在线程池释放。销毁完成前不允许第二个会话加载。
                let _ = tokio::task::spawn_blocking(move || {
                    drop(voice);
                    drop(session);
                })
                .await;
            }
            return;
        }
    }

    /// 查询缓存，或在独占会话后推理。缓存检查会在等待期间完成的重复项上再跑一次。
    async fn generate(
        &'static self,
        key: Key,
        cache_only: bool,
        preview: bool,
    ) -> Result<Vec<u8>, String> {
        let (generation, hit) = {
            let mut state = self.state();
            if key.revision < state.min_revision {
                return Err(STALE.into());
            }
            if state.pack != Some(key.pack) {
                self.reset(&mut state);
                state.pack = Some(key.pack);
            }
            let hit = state.read(&key, preview);
            (state.generation, hit)
        };

        if let Some(audio) = hit {
            return Ok(audio.as_ref().clone());
        }
        if cache_only {
            return Ok(Vec::new());
        }
        let mut session = self.session.lock().await;
        let hit = {
            let mut state = self.state();
            if state.generation != generation {
                return Err(STALE.into());
            }
            state.read(&key, preview)
        };
        if let Some(audio) = hit {
            return Ok(audio.as_ref().clone());
        }

        tokio::task::spawn_blocking(move || {
            if session
                .as_ref()
                .is_some_and(|(active, _)| *active != generation)
            {
                *session = None;
            }
            self.check_generation(generation)?;
            if session.is_none() {
                *session = Some((generation, Voice::load()?));
            }
            let voice = &mut session.as_mut().expect("已加载的会话").1;
            let result = voice.render(&key, || self.check_generation(generation));
            let mut state = self.state();
            if state.generation != generation {
                drop(state);
                *session = None;
                return Err(STALE.into());
            }

            if state.idle_until.replace(Instant::now() + IDLE).is_none() {
                tokio::spawn(self.release_idle());
            }
            let audio = result?;
            if preview || audio.len() > CACHE_BYTES {
                return Ok(audio);
            }
            let audio = Arc::new(audio);
            state.store(key, Arc::clone(&audio));
            drop(state);
            drop(session);
            Ok(audio.as_ref().clone())
        })
        .await
        .map_err(|error| format!("本地语音工作线程失败：{error}"))?
    }
}

/// 运行已验证的本地请求。试听绕过学习缓存，但可以共享会话。
pub(crate) async fn generate(
    text: String,
    hint: Option<String>,
    speed: f64,
    cache_only: bool,
    preview: bool,
    revision: u64,
) -> Result<Vec<u8>, String> {
    let pack = inspect();
    let identity = match (pack.status, pack.version, pack.voices.first()) {
        ("ready", Some(version), Some(&voice)) => PackIdentity { version, voice },
        _ => {
            let mut state = ENGINE.state();
            if state.pack.take().is_some() {
                ENGINE.reset(&mut state);
            }
            return if cache_only {
                Ok(Vec::new())
            } else {
                Err(pack_error(&pack))
            };
        }
    };
    let key = Key {
        pack: identity,
        revision,
        text,
        hint,
        speed: (speed as f32).to_bits(),
    };
    ENGINE.generate(key, cache_only, preview).await
}

/// 保存配置时同时发布新版本，防止旧请求在失效之后才进入本地队列。
pub(crate) fn invalidate_for_revision(revision: u64) {
    let mut state = ENGINE.state();
    state.min_revision = revision;
    ENGINE.reset(&mut state);
}

/// 桌面退出时先撤销等待者，再等当前原生调用结束，确保先释放会话再卸载运行库。
#[cfg(desktop)]
pub(crate) async fn shutdown() {
    // SQLite 的版本上限为 i64::MAX，退出后不会再有可派发的版本。
    invalidate_for_revision(u64::MAX);
    let _ = tokio::task::spawn_blocking(|| {
        let mut session = ENGINE.session.blocking_lock();
        ENGINE.state().idle_until = None;
        *session = None;
    })
    .await;
}

/// 将组件状态转换为离线修复提示。
pub(super) fn pack_error(pack: &Pack) -> String {
    match pack.status {
        "missing" => "缺少本地语音资源，请重新安装当前平台的拾词发布包。",
        "incompatible" => "本地语音资源与当前版本或架构不匹配，请重新安装对应的拾词发布包。",
        "unsupported" => "当前设备不支持本地语音组件。",
        _ => "本地语音组件已损坏，请重新安装。",
    }
    .into()
}

/// 同一包中的词典、Eleanor 声线和 CPU 会话。
struct Voice {
    /// 已解析的发音规则、词典与词表。
    pronunciation: Pronunciation,
    /// 按音素长度索引的风格向量。
    style: Vec<f32>,
    /// 当前包的唯一原生模型会话。
    session: CpuSession,
}

impl Voice {
    /// 延迟读取并校验整个组件，只有成功后才发布会话。
    fn load() -> Result<Self, String> {
        let resources = pack::load()?;
        let pronunciation = Pronunciation::new(&resources.dictionary, &resources.vocab)?;
        if resources.style.len() != MAX_TOKENS * STYLE_WIDTH * size_of::<f32>() {
            return Err("本地语音组件的 Eleanor 声线长度不正确。".into());
        }
        let style: Vec<f32> = resources
            .style
            .chunks_exact(size_of::<f32>())
            .map(|chunk| f32::from_le_bytes(chunk.try_into().expect("长度已校验")))
            .collect();
        if style.iter().any(|value| !value.is_finite()) {
            return Err("本地语音组件的 Eleanor 声线含无效值。".into());
        }
        let session = CpuSession::open(&resources.runtime, &resources.model)?;
        Ok(Self {
            pronunciation,
            style,
            session,
        })
    }

    /// 按发音规则切段，以带边界的实际长度选取风格，并生成一份完整 WAV。
    fn render(
        &mut self,
        key: &Key,
        current: impl Fn() -> Result<(), String>,
    ) -> Result<Vec<u8>, String> {
        let segments = self
            .pronunciation
            .segments(&key.text, key.hint.as_deref())?;
        let mut wav = vec![0; wave::HEADER_BYTES];
        for (index, mut ids) in segments.into_iter().enumerate() {
            current()?;
            if !(3..=MAX_TOKENS).contains(&ids.len())
                || ids.first() != Some(&0)
                || ids.last() != Some(&0)
            {
                return Err("本地发音音素长度或边界无效，请缩短文本后重试。".into());
            }
            if index > 0 {
                wav.resize(wav.len() + wave::GAP_BYTES, 0);
            }
            let start = (ids.len() - 1) * STYLE_WIDTH;
            let style = &mut self.style[start..start + STYLE_WIDTH];
            self.session
                .infer(&mut ids, style, f32::from_bits(key.speed), &mut wav)?;
        }
        wave::finish(wav)
    }
}
