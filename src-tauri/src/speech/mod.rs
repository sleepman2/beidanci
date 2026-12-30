pub(crate) mod local;
mod settings;
mod transport;

use std::{future::Future, sync::MutexGuard};

use reqwest::Url;
use rusqlite::{params, Connection, OptionalExtension};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use tauri::{ipc::Response, State};

use crate::Database;
use settings::{check_revision, normalize_endpoint, read_key, Engine, DATABASE_ERROR};
pub use settings::{Draft, SettingsView};

/// 例句与兼容在线试听使用的固定文本。
const SAMPLE: &str = "Practice makes progress.";

/// 本地单词试听使用的固定文本。
const WORD_SAMPLE: &str = "apple";

/// 单次合成的文本长度上限，足够覆盖学习例句。
const MAX_CHARACTERS: usize = 2_000;

/// 只保留近期写入的有限条语音，控制本地缓存占用。
const CACHE_ENTRIES: u32 = 128;

/// 本地语音缓存保留的 MP3 总字节上限，与单次响应大小上限保持一致。
const CACHE_BYTES: i64 = 2 * 1024 * 1024;

/// 缓存表结构与既有版本一致，保留历史条目的缓存身份。
const CACHE_SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS speech_cache (
    id INTEGER PRIMARY KEY,
    cache_key TEXT NOT NULL UNIQUE,
    mp3 BLOB NOT NULL
);";

/// 没有地址时明确提示发音服务尚未配置。
const MISSING_ENDPOINT: &str = "发音服务未配置，请先填写服务地址或选择本地语音。";

/// 学习页面发音场景，分别读取设置中的速度与自动播放选项。
#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// 单词或短语。
    Word,
    /// 学习例句。
    Sentence,
}

impl Kind {
    /// 根据发音场景确定请求语速，未开启对应自动播放时返回空值。
    fn speed(&self, preferences: &settings::Preferences, automatic: bool) -> Option<f64> {
        let (autoplay, speed) = match self {
            Self::Word => (preferences.auto_word, preferences.word_speed),
            Self::Sentence => (preferences.auto_sentence, preferences.sentence_speed),
        };
        if automatic && !autoplay {
            return None;
        }
        Some(speed)
    }
}

/// 获取应用共享数据库锁，网络请求期间释放。
fn connection(db: &Database) -> Result<MutexGuard<'_, Connection>, String> {
    db.0.lock().map_err(|_| DATABASE_ERROR.into())
}

/// 获取仍属于该配置版本的数据库锁，便于分派或写回结果。
fn current_connection(db: &Database, revision: u64) -> Result<MutexGuard<'_, Connection>, String> {
    let connection = connection(db)?;
    check_revision(Some(revision), settings::revision(&connection)?)?;
    Ok(connection)
}

/// 使用内置资源的全新安装默认离线，保持已有学习数据库的发音模式。
pub(crate) fn initialize_bundled_mode(
    connection: &mut Connection,
    bundled: bool,
) -> Result<(), String> {
    if bundled && local::inspect().status == "ready" {
        settings::initialize_new_database(connection)?;
    }
    Ok(())
}

/// 读取可展示的设置与凭据状态。
#[tauri::command]
pub fn get_speech(db: State<'_, Database>) -> Result<SettingsView, String> {
    let saved = settings::load(&*connection(&db)?)?;
    Ok(saved.view(local::inspect()))
}

/// 保存语音偏好，密钥由当前系统的凭据后端处理。
#[tauri::command]
pub async fn save_speech(db: State<'_, Database>, draft: Draft) -> Result<SettingsView, String> {
    let pack = local::inspect();
    Ok(commit_speech(&db, draft, &pack)?.view(pack))
}

/// 保存后在同一数据库临界区通知本地引擎，防止新请求复用旧缓存。
fn commit_speech(
    db: &Database,
    draft: Draft,
    pack: &local::Pack,
) -> Result<settings::Saved, String> {
    let mut connection = connection(db)?;
    let (saved, changed) = settings::save(&mut connection, draft, pack)?;
    if changed {
        local::invalidate_for_revision(saved.revision);
    }
    Ok(saved)
}

/// 设置页可以试用的引擎与对应的授权信息。
enum DraftRoute {
    /// 本地试听仅使用草稿速度和版本。
    Local,
    /// 在线试听或音色查询的已验证目标。
    Online {
        /// 规范化后的在线语音端点。
        endpoint: Url,
        /// 草稿提供的密钥或当前端点关联的凭据。
        key: Option<String>,
    },
}

/// 先检查当前模式与版本，再决定是否允许草稿访问在线凭据。
fn draft_target(
    db: &Database,
    draft: &mut Draft,
    use_saved_online: bool,
    read_credential: impl FnOnce(&Url, Option<&str>) -> Result<Option<String>, String>,
) -> Result<(DraftRoute, u64), String> {
    let connection = connection(db)?;
    let saved = settings::load(&connection)?;
    check_revision(draft.expected_revision, saved.revision)?;
    let local = draft.local_preferences(&saved.local)?;
    if local.engine == Engine::Local {
        draft.validate_speeds()?;
        return Ok((DraftRoute::Local, saved.revision));
    }
    // 只有显式请求当前版本原样保留的在线配置，才可在本地模式下读取其凭据。
    if saved.local.engine == Engine::Local
        && (!use_saved_online
            || draft.expected_revision.is_none()
            || draft.preferences.base_url != saved.preferences.base_url
            || draft.preferences.voice != saved.preferences.voice
            || draft.key.is_some()
            || draft.clear_key)
    {
        return Err("请先保存高级在线模式，再使用在线语音服务。".into());
    }
    let endpoint = draft.validate()?.ok_or(MISSING_ENDPOINT)?;
    let key = match draft.key.take() {
        Some(key) => Some(key),
        None => read_credential(&endpoint, saved.slot_for(&endpoint, draft.clear_key))?,
    };
    Ok((DraftRoute::Online { endpoint, key }, saved.revision))
}

/// 用编辑中的设置合成固定样本，前端可用作连通性测试或试听。
/// 显式允许使用保留配置的参数只对例句生效，旧客户端可省略。
#[tauri::command]
pub async fn test_speech(
    db: State<'_, Database>,
    draft: Draft,
    kind: Option<Kind>,
    use_saved_online: Option<bool>,
) -> Result<Response, String> {
    preview_audio(
        &db,
        draft,
        kind,
        use_saved_online.unwrap_or(false),
        read_key,
    )
    .await
    .map(Response::new)
}

/// 试听读草稿偏好，并在返回音频或错误前检查设置版本。凭据读取可用隔离夹具验证。
async fn preview_audio(
    db: &Database,
    mut draft: Draft,
    kind: Option<Kind>,
    use_saved_online: bool,
    read_credential: impl FnOnce(&Url, Option<&str>) -> Result<Option<String>, String>,
) -> Result<Vec<u8>, String> {
    let use_saved_online = use_saved_online && matches!(kind, Some(Kind::Sentence));
    let (route, revision) = draft_target(db, &mut draft, use_saved_online, read_credential)?;
    match route {
        DraftRoute::Local => {
            let (sample, speed) = match kind {
                Some(Kind::Word) => (WORD_SAMPLE, draft.preferences.word_speed),
                _ => (SAMPLE, draft.preferences.sentence_speed),
            };
            render_local(db, sample, None, speed, false, true, revision).await
        }
        DraftRoute::Online { endpoint, key } => {
            let request = transport::synthesize_preview(
                endpoint,
                key.as_deref(),
                SAMPLE,
                &draft.preferences.voice,
                draft.preferences.sentence_speed,
            );
            let result = start_online(db, revision, request).await;
            drop(current_connection(db, revision)?);
            result
        }
    }
}

/// 查询编辑中目标的可用英语音色。
#[tauri::command]
pub async fn list_voices(db: State<'_, Database>, draft: Draft) -> Result<Vec<String>, String> {
    draft_voices(&db, draft).await
}

/// 本地音色取自包清单，在线查询沿用同源服务接口。
async fn draft_voices(db: &Database, mut draft: Draft) -> Result<Vec<String>, String> {
    let (route, revision) = draft_target(db, &mut draft, false, read_key)?;
    let result = match route {
        DraftRoute::Local => Ok(local::inspect()
            .voices
            .into_iter()
            .map(str::to_owned)
            .collect()),
        DraftRoute::Online { endpoint, key } => {
            start_online(
                db,
                revision,
                transport::list_voices(endpoint, key.as_deref()),
            )
            .await
        }
    };
    drop(current_connection(db, revision)?);
    result
}

/// 在线传输首次轮询与保存共用数据库锁，等待响应期间不持锁。
async fn start_online<T>(
    db: &Database,
    revision: u64,
    request: impl Future<Output = Result<T, String>>,
) -> Result<T, String> {
    transport::start_guarded(request, || current_connection(db, revision)).await
}

/// 本地试听和学习共用引擎，加载、查缓存和推理均在数据库锁外。
async fn render_local(
    db: &Database,
    text: &str,
    hint: Option<&str>,
    speed: f64,
    cache_only: bool,
    preview: bool,
    revision: u64,
) -> Result<Vec<u8>, String> {
    let result = local::generate(
        text.into(),
        hint.map(str::to_owned),
        speed,
        cache_only,
        preview,
        revision,
    )
    .await;
    drop(current_connection(db, revision)?);
    result
}

/// 用已保存设置生成发音；自动播放关闭或仅查缓存未命中时返回空二进制响应。
#[tauri::command]
pub async fn synthesize(
    db: State<'_, Database>,
    text: String,
    kind: Kind,
    automatic: bool,
    cache_only: Option<bool>,
    expected_revision: Option<u64>,
    pronunciation_hint: Option<String>,
) -> Result<Response, String> {
    synthesize_audio(
        db.inner(),
        &text,
        &kind,
        automatic,
        cache_only.unwrap_or(false),
        expected_revision,
        pronunciation_hint.as_deref(),
    )
    .await
    .map(Response::new)
}

/// 执行已保存设置的合成流程，缓存未命中且仅查缓存时不读取凭据或访问网络。
async fn synthesize_audio(
    db: &Database,
    text: &str,
    kind: &Kind,
    automatic: bool,
    cache_only: bool,
    expected_revision: Option<u64>,
    pronunciation_hint: Option<&str>,
) -> Result<Vec<u8>, String> {
    let text = text.trim();
    let (route, speed, revision) = {
        let connection = connection(db)?;
        let saved = settings::load(&connection)?;
        check_revision(expected_revision, saved.revision)?;
        let preferences = &saved.preferences;
        let Some(speed) = kind.speed(preferences, automatic) else {
            return Ok(Vec::new());
        };
        if text.is_empty() || text.chars().count() > MAX_CHARACTERS {
            return Err("发音文本须为 1 至 2000 个字符。".into());
        }
        let route = match saved.local.engine {
            Engine::Local => None,
            Engine::Online => {
                let endpoint = match normalize_endpoint(&preferences.base_url)? {
                    Some(endpoint) => endpoint,
                    None if cache_only => return Ok(Vec::new()),
                    None => return Err(MISSING_ENDPOINT.into()),
                };
                let slot = saved.slot_for(&endpoint, false);
                let cache_key = cache_key(&endpoint, slot, &preferences.voice, speed, text);
                if let Some(audio) = read_cache(&connection, &cache_key) {
                    return Ok(audio);
                }
                if cache_only {
                    return Ok(Vec::new());
                }
                let key = read_key(&endpoint, slot)?;
                Some((endpoint, key, saved.preferences.voice, cache_key))
            }
        };
        (route, speed, saved.revision)
    };
    let Some((endpoint, key, voice, cache_key)) = route else {
        let hint = pronunciation_hint.filter(|_| matches!(kind, Kind::Word));
        return render_local(db, text, hint, speed, cache_only, false, revision).await;
    };
    let request = transport::synthesize(endpoint, key.as_deref(), text, &voice, speed);
    let result = start_online(db, revision, request).await;
    let connection = current_connection(db, revision)?;
    let audio = result?;
    if current_cache_key(&connection, kind, automatic, text).as_deref() == Some(cache_key.as_str())
    {
        write_cache(&connection, &cache_key, &audio);
    }
    Ok(audio)
}

/// 重新读取已保存设置并生成当前有效缓存键，用于丢弃配置变化后的过期写入。
fn current_cache_key(
    connection: &Connection,
    kind: &Kind,
    automatic: bool,
    text: &str,
) -> Option<String> {
    let saved = settings::load(connection).ok()?;
    if saved.local.engine != Engine::Online {
        return None;
    }
    let preferences = &saved.preferences;
    let speed = kind.speed(preferences, automatic)?;
    let endpoint = normalize_endpoint(&preferences.base_url).ok()??;
    let slot = saved.slot_for(&endpoint, false);
    Some(cache_key(&endpoint, slot, &preferences.voice, speed, text))
}

/// 服务、凭据版本、语音参数或文本变化时使用独立缓存条目，保持既有键格式以复用历史缓存。
fn cache_key(endpoint: &Url, slot: Option<&str>, voice: &str, speed: f64, text: &str) -> String {
    let identity = format!(
        "edge-mp3-v1\n{endpoint}\n{}\n{voice}\n{speed}\n{text}",
        slot.unwrap_or_default()
    );
    format!("{:x}", Sha256::digest(identity.as_bytes()))
}

/// 读取可用缓存，缓存自成一表，故障时可以继续请求语音服务。
fn read_cache(connection: &Connection, key: &str) -> Option<Vec<u8>> {
    connection
        .query_row(
            "SELECT mp3 FROM speech_cache WHERE cache_key = ?1",
            [key],
            |row| row.get::<_, Vec<u8>>(0),
        )
        .optional()
        .ok()
        .flatten()
        .filter(|audio| transport::looks_like_mp3(audio))
}

/// 同时按写入顺序和累计字节淘汰旧音频，启动时也对旧版本已有的缓存应用预算。
pub fn trim_cache(connection: &Connection) -> rusqlite::Result<()> {
    connection.execute(
        "DELETE FROM speech_cache WHERE id IN (
            SELECT id FROM (
                SELECT id, ROW_NUMBER() OVER (ORDER BY id DESC) AS position,
                       SUM(length(mp3)) OVER (ORDER BY id DESC) AS retained_bytes
                FROM speech_cache
            )
            WHERE position > ?1 OR retained_bytes > ?2
        )",
        params![CACHE_ENTRIES, CACHE_BYTES],
    )?;
    Ok(())
}

/// 写入和淘汰使用同一事务，失败时保留原有缓存并允许本次播放。
fn write_cache(connection: &Connection, key: &str, audio: &[u8]) {
    if audio.len() > CACHE_BYTES as usize {
        return;
    }
    let Ok(transaction) = connection.unchecked_transaction() else {
        return;
    };
    let result = transaction.execute_batch(CACHE_SCHEMA).and_then(|_| {
        transaction.execute(
            "INSERT OR REPLACE INTO speech_cache (cache_key, mp3) VALUES (?1, ?2)",
            params![key, audio],
        )
    });
    if result.is_ok() && trim_cache(&transaction).is_ok() {
        let _ = transaction.commit();
    }
}

#[cfg(test)]
mod tests;
