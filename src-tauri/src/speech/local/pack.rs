//! 桌面版优先读取应用内置资源，Android 直接访问签名 APK 内的公共资源。
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        LazyLock, OnceLock,
    },
};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// 设置页只接收状态与安装信息，实际路径由本机决定。
#[derive(Clone, Debug, Serialize)]
pub(crate) struct Pack {
    /// 当前平台、版本及完整性检查结果。
    pub status: &'static str,
    /// 与模型、发音规则和运行库绑定的发行版本。
    pub version: Option<&'static str>,
    /// 当前架构使用的模型、词典和推理库总字节数。
    pub bytes: Option<u64>,
    /// 只有可用组件能参与试听与合成。
    pub voices: Vec<&'static str>,
}

/// 会话创建时一次性消费已校验的资源。
pub(crate) struct Resources {
    /// Pico INT4 权重。
    pub model: Vec<u8>,
    /// Eleanor 的浮点声线矩阵。
    pub style: Vec<u8>,
    /// 英语单词到音素的映射。
    pub dictionary: Vec<u8>,
    /// 训练时使用的音素编号。
    pub vocab: Vec<u8>,
    /// 桌面为已校验的绝对路径，手机交给系统从 APK 加载。
    pub runtime: PathBuf,
}

/// 从编译进程序的清单读取长度与摘要，组件自身不能替换信任依据。
#[derive(Deserialize)]
struct FileSpec {
    /// 读取前限制长度，避免异常文件引起大额分配。
    bytes: u64,
    /// 原始文件的 SHA-256 小写十六进制串。
    sha256: String,
}

/// 每个目标系统只加载当前架构对应的推理库。
#[derive(Deserialize)]
struct Runtime {
    /// 库文件名。
    name: String,
    /// 与公共资源沿用同一校验方式。
    #[serde(flatten)]
    file: FileSpec,
}

/// 构建工具与运行时共用同一份发行清单。
#[derive(Deserialize)]
struct Manifest {
    /// 组件子目录名。
    version: String,
    /// 所有平台共用的模型、声线、词典和词表。
    files: BTreeMap<String, FileSpec>,
    /// 操作系统或 Android ABI 对应的推理库。
    runtimes: BTreeMap<String, Runtime>,
}

/// 固定发行清单，不接受从设置或 IPC 指定的路径。
static MANIFEST: LazyLock<Manifest> = LazyLock::new(|| {
    serde_json::from_str(include_str!("pico.json")).expect("内置语音资源清单格式错误")
});

/// 同长度的文件损坏只有合成前能检出。组件更换需退出应用，重启后重新校验。
static DAMAGED: AtomicBool = AtomicBool::new(false);

/// 在当前 ABI 没有配套运行库时关闭本地入口。
fn runtime() -> Option<&'static Runtime> {
    let target = match (std::env::consts::OS, std::env::consts::ARCH) {
        ("windows", "x86_64") => "windows-x64",
        ("linux", "x86_64") => "linux-x64",
        ("android", "aarch64") => "arm64-v8a",
        ("android", "arm") => "armeabi-v7a",
        ("android", "x86_64") => "x86_64",
        _ => return None,
    };
    MANIFEST.runtimes.get(target)
}

#[cfg(not(target_os = "android"))]
/// 首次初始化后固定资源目录，后续合成不受工作目录变化影响。
static DIRECTORY: OnceLock<PathBuf> = OnceLock::new();

#[cfg(not(target_os = "android"))]
/// 升级在两次重命名之间中断时，只读取原先的活动包。新包仍由维护程序验证并激活。
fn installed(base: &Path) -> PathBuf {
    let speech = base.join("speech");
    let active = speech.join(&MANIFEST.version);
    let previous = speech
        .join(format!(".{}.install", MANIFEST.version))
        .join("old");
    if !active.exists() && previous.is_dir() {
        return previous;
    }
    active
}

#[cfg(not(target_os = "android"))]
/// 优先使用应用专属的内置目录，兼容旧版放在程序同级或用户数据目录的组件。
fn desktop_directory(data: &Path, resources: Option<&Path>, bin: Option<&Path>) -> (PathBuf, bool) {
    if let Some(dir) = resources
        .map(|base| base.join("bundled-speech").join(&MANIFEST.version))
        .filter(|dir| dir.is_dir())
    {
        return (dir, true);
    }
    let portable = bin.map(installed).filter(|dir| dir.is_dir());
    (portable.unwrap_or_else(|| installed(data)), false)
}

#[cfg(not(target_os = "android"))]
/// 固定当前进程的语音来源，返回是否由应用发布包内置。
pub(crate) fn init(data: &Path, resources: Option<&Path>) -> bool {
    let exe = std::env::current_exe().ok();
    let (directory, bundled) =
        desktop_directory(data, resources, exe.as_deref().and_then(Path::parent));
    let _ = DIRECTORY.set(directory);
    bundled
}

#[cfg(not(target_os = "android"))]
/// 轻量探测。资源哈希和运行库加载留给阻塞工作线程。
fn probe(dir: &Path, runtime: &Runtime) -> &'static str {
    if !dir.is_dir() {
        return "missing";
    }
    for (name, spec) in &MANIFEST.files {
        if !matches!(dir.join(name).symlink_metadata(), Ok(m) if m.is_file() && m.len() == spec.bytes)
        {
            return "damaged";
        }
    }
    match dir.join(&runtime.name).symlink_metadata() {
        Ok(meta) if meta.is_file() && meta.len() == runtime.file.bytes => "ready",
        Ok(_) => "incompatible",
        Err(_) => "damaged",
    }
}

/// 设置读取与缓存查询都不创建会话。
pub(crate) fn inspect() -> Pack {
    let mut pack = Pack {
        status: "unsupported",
        version: None,
        bytes: None,
        voices: Vec::new(),
    };
    let Some(runtime) = runtime() else {
        return pack;
    };
    #[cfg(not(target_os = "android"))]
    let status = DIRECTORY.get().map_or("missing", |dir| probe(dir, runtime));
    #[cfg(target_os = "android")]
    let status = android::status();
    pack.status = if DAMAGED.load(Ordering::Acquire) {
        "damaged"
    } else {
        status
    };
    if pack.status == "ready" {
        pack.version = Some(&MANIFEST.version);
        pack.bytes =
            Some(MANIFEST.files.values().map(|file| file.bytes).sum::<u64>() + runtime.file.bytes);
        pack.voices.push("eleanor");
    }
    pack
}

/// 以同一文件句柄读取有界内容，拒绝替换、截断和长度相同的修改。
fn verified(reader: impl std::io::Read, spec: &FileSpec) -> Result<Vec<u8>, String> {
    use std::io::Read;
    let mut bytes = Vec::with_capacity(spec.bytes as usize);
    reader
        .take(spec.bytes + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "无法读取本地语音组件，请检查安装。")?;
    if bytes.len() as u64 != spec.bytes || format!("{:x}", Sha256::digest(&bytes)) != spec.sha256 {
        return Err("本地语音组件校验失败，请重新安装并重启拾词。".into());
    }
    Ok(bytes)
}

/// 完整校验失败后禁止继续把该组件报告为可用。
pub(crate) fn load() -> Result<Resources, String> {
    let runtime = runtime().ok_or("当前平台暂不支持本地发音。")?;
    if inspect().status != "ready" {
        return Err("请安装匹配的语音包后重启拾词。".into());
    }
    let result = read_resources(runtime);
    if result.is_err() {
        DAMAGED.store(true, Ordering::Release);
    }
    result
}

/// 读取可信清单中的公共文件。Android 运行库由包管理器校验签名和架构。
fn read_resources(runtime: &Runtime) -> Result<Resources, String> {
    #[cfg(not(target_os = "android"))]
    let dir = DIRECTORY.get().ok_or("本地语音组件未安装。")?;
    #[cfg(not(target_os = "android"))]
    let library = {
        let path = dir.join(&runtime.name);
        let file = std::fs::File::open(&path).map_err(|_| "无法读取本地语音运行库。")?;
        // 动态库由系统按路径加载，校验时流式计算摘要，避免再分配一整份运行库。
        use std::io::Read;
        let mut digest = Sha256::new();
        let length = std::io::copy(&mut file.take(runtime.file.bytes + 1), &mut digest)
            .map_err(|_| "无法校验本地语音运行库。")?;
        if length != runtime.file.bytes || format!("{:x}", digest.finalize()) != runtime.file.sha256
        {
            return Err("本地语音运行库校验失败，请重新安装并重启拾词。".into());
        }
        path
    };
    #[cfg(target_os = "android")]
    let library = PathBuf::from(&runtime.name);

    let read = |name: &str| {
        #[cfg(not(target_os = "android"))]
        let file = std::fs::File::open(dir.join(name)).map_err(|_| "无法读取本地语音文件。")?;
        #[cfg(target_os = "android")]
        let file = android::open(name).ok_or("安装包缺少语音资源。")?;
        verified(file, &MANIFEST.files[name])
    };
    Ok(Resources {
        model: read("model.onnx")?,
        style: read("style.bin")?,
        dictionary: read("dictionary.json")?,
        vocab: read("vocab.json")?,
        runtime: library,
    })
}

#[cfg(target_os = "android")]
mod android {
    use super::*;
    use jni::{
        objects::{GlobalRef, JObject},
        JavaVM,
    };
    use ndk::asset::{Asset, AssetManager};
    use std::{ffi::CString, ptr::NonNull};

    /// 原生管理器借用 Java 资源对象，进程级全局引用保证后台推理期间仍然有效。
    static ASSETS: OnceLock<(AssetManager, GlobalRef)> = OnceLock::new();

    /// Tao 在应用启动前注册 JVM 和 Application 全局引用。在当前线程取得资源管理器。
    pub(super) fn init() -> Option<()> {
        let context = ndk_context::android_context();
        // SAFETY: Tao 持有唯一 JVM 和全局 Application。这里只在当前调用期间借用句柄。
        let vm = unsafe { JavaVM::from_raw(context.vm().cast()) }.ok()?;
        let mut env = vm.attach_current_thread().ok()?;
        let app = unsafe { JObject::from_raw(context.context().cast()) };
        let assets = env
            .call_method(
                &app,
                "getAssets",
                "()Landroid/content/res/AssetManager;",
                &[],
            )
            .ok()?
            .l()
            .ok()?;
        let assets = env.new_global_ref(env.auto_local(assets)).ok()?;
        // SAFETY: 指针来自上述 AssetManager，连同 Java 全局引用一起保存。
        let native =
            unsafe { ndk_sys::AAssetManager_fromJava(env.get_raw(), assets.as_obj().as_raw()) };
        let manager = unsafe { AssetManager::from_ptr(NonNull::new(native)?) };
        let _ = ASSETS.set((manager, assets));
        Some(())
    }

    /// APK 内只保留一份公共模型，多个 ABI 一起安装时也无需解压到用户目录。
    pub(super) fn open(name: &str) -> Option<Asset> {
        let path = CString::new(format!("speech/{}/{name}", MANIFEST.version)).ok()?;
        ASSETS.get()?.0.open(&path)
    }

    /// APK 安装后资源固定，首次读取设置时检查一次。
    pub(super) fn status() -> &'static str {
        /// 签名包版本在进程存活期间不会改变。
        static STATUS: OnceLock<&str> = OnceLock::new();
        STATUS.get_or_init(|| {
            if open("model.onnx").is_none() {
                return "missing";
            }
            if MANIFEST.files.iter().all(|(name, spec)| {
                open(name).is_some_and(|file| file.length() as u64 == spec.bytes)
            }) {
                "ready"
            } else {
                "damaged"
            }
        })
    }
}

#[cfg(target_os = "android")]
/// 初始化 APK 资源管理器，发布包是否可用由资源状态检查确认。
pub(crate) fn init(_data: &Path, _resources: Option<&Path>) -> bool {
    let _ = android::init();
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    /// PKG-06 只有活动目录未就位时才读取中断前的旧包，候选与停用目录都不参与。
    #[cfg(not(target_os = "android"))]
    #[test]
    fn interrupted_install_keeps_previous_pack_available() {
        let root = std::env::temp_dir().join(format!("pico-test-{}", uuid::Uuid::new_v4()));
        let active = root.join("speech/pico-v1");
        let staging = root.join("speech/.pico-v1.install");
        let old = staging.join("old");
        std::fs::create_dir_all(staging.join("candidate")).unwrap();
        std::fs::create_dir_all(root.join("speech/pico-v1.disabled")).unwrap();
        assert_eq!(installed(&root), active);
        std::fs::create_dir(&old).unwrap();
        assert_eq!(installed(&root), old);
        std::fs::create_dir(&active).unwrap();
        assert_eq!(installed(&root), active);
        std::fs::remove_dir_all(root).unwrap();
    }

    /// 内置资源优先于用户旧组件，开发版仍可读取原有的两个安装位置。
    #[cfg(not(target_os = "android"))]
    #[test]
    fn bundled_directory_takes_precedence() {
        let root = std::env::temp_dir().join(format!("tts-bundle-{}", uuid::Uuid::new_v4()));
        let data = root.join("data");
        let bin = root.join("bin");
        let resources = root.join("resources");
        let portable = installed(&bin);
        let bundled = resources.join("bundled-speech").join(&MANIFEST.version);
        assert_eq!(
            desktop_directory(&data, Some(&resources), Some(&bin)),
            (installed(&data), false)
        );
        std::fs::create_dir_all(&portable).unwrap();
        assert_eq!(
            desktop_directory(&data, Some(&resources), Some(&bin)),
            (portable, false)
        );
        std::fs::create_dir_all(&bundled).unwrap();
        assert_eq!(
            desktop_directory(&data, Some(&resources), Some(&bin)),
            (bundled, true)
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    /// 发布清单必须覆盖三个 Android ABI 和两个桌面目标。
    #[test]
    fn pack_targets_have_matching_files() {
        for target in [
            "windows-x64",
            "linux-x64",
            "arm64-v8a",
            "armeabi-v7a",
            "x86_64",
        ] {
            let runtime = &MANIFEST.runtimes[target];
            assert_eq!(runtime.file.sha256.len(), 64);
            assert!(runtime.file.bytes > 0);
        }
        assert_eq!(MANIFEST.files["style.bin"].bytes, 510 * 256 * 4);
    }

    /// PKG-05 同长度的损坏必须在加载本地代码前被拒绝。
    #[test]
    fn refuses_changed_or_extra_bytes() {
        let spec = FileSpec {
            bytes: 3,
            sha256: "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad".into(),
        };
        assert_eq!(verified(&b"abc"[..], &spec).unwrap(), b"abc");
        for input in [&b"ab"[..], &b"abd"[..], &b"abcd"[..]] {
            assert!(verified(input, &spec).is_err());
        }
    }
}
