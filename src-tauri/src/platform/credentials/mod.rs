//! 跨平台凭据存储：Windows 使用凭据管理器，Linux 使用 Secret Service，Android 使用密钥库保护的私有密文文件。

/// 语音服务在凭据存储中的服务名，与 Windows 历史条目保持一致。
pub(crate) const SPEECH_SERVICE: &str = "beidanci.edge-tts";

/// 同步服务在凭据存储中的服务名，与 Windows 历史条目保持一致。
pub(crate) const SYNC_SERVICE: &str = "beidanci.sync";

/// 凭据后端的内部失败类别，调用方据此生成不泄露底层细节的中文提示。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CredentialError {
    /// 指定作用域没有已保存的凭据。
    NotFound,
    /// 平台凭据后端尚未就绪或无法打开。
    Unavailable,
    /// 平台凭据后端拒绝读取、写入或删除。
    Failed,
}

/// 返回当前平台凭据存储在中文提示中的名称。
#[cfg(target_os = "windows")]
fn store_name() -> &'static str {
    "Windows 凭据管理器"
}

/// 返回当前平台凭据存储在中文提示中的名称。
#[cfg(target_os = "linux")]
fn store_name() -> &'static str {
    "Linux 系统密钥环"
}

/// 返回当前平台凭据存储在中文提示中的名称。
#[cfg(target_os = "android")]
fn store_name() -> &'static str {
    "Android 密钥库"
}

/// 返回当前平台凭据存储在中文提示中的名称。
#[cfg(not(any(target_os = "windows", target_os = "linux", target_os = "android")))]
fn store_name() -> &'static str {
    "系统凭据管理器"
}

/// 生成凭据后端不可用时的统一提示。
fn unavailable_message() -> String {
    #[cfg(target_os = "linux")]
    return "无法打开系统密钥环，请确认 Secret Service 已启动并解锁密钥环。".into();
    #[cfg(not(target_os = "linux"))]
    format!("无法打开 {}。", store_name())
}

/// 读取语音服务密钥；缺失与后端故障分别转换为既有中文提示。
pub(crate) fn speech_read(account: &str) -> Result<String, String> {
    backend::read(SPEECH_SERVICE, account).map_err(|error| match error {
        CredentialError::NotFound => "已保存的语音密钥缺失，请重新输入或移除密钥。".into(),
        CredentialError::Unavailable => unavailable_message(),
        CredentialError::Failed => format!("无法读取 {}中的语音密钥。", store_name()),
    })
}

/// 写入语音服务密钥；失败时不泄露密钥内容。
pub(crate) fn speech_write(account: &str, secret: &str) -> Result<(), String> {
    backend::write(SPEECH_SERVICE, account, secret).map_err(|error| match error {
        CredentialError::Unavailable => unavailable_message(),
        _ => format!("无法保存语音密钥到 {}。", store_name()),
    })
}

/// 删除语音服务密钥；条目本就不存在时保持幂等成功。
pub(crate) fn speech_delete(account: &str) -> Result<(), String> {
    match backend::delete(SPEECH_SERVICE, account) {
        Ok(()) | Err(CredentialError::NotFound) => Ok(()),
        Err(CredentialError::Unavailable) => Err(unavailable_message()),
        Err(CredentialError::Failed) => Err(format!("无法移除 {}中的语音密钥。", store_name())),
    }
}

/// 读取同步服务密钥；缺少条目时提示用户重新输入。
pub(crate) fn sync_read(account: &str) -> Result<String, String> {
    backend::read(SYNC_SERVICE, account).map_err(|error| match error {
        CredentialError::NotFound => "已保存的同步密钥缺失，请重新输入。".into(),
        CredentialError::Unavailable => unavailable_message(),
        CredentialError::Failed => format!("无法读取 {}中的同步密钥。", store_name()),
    })
}

/// 写入同步服务密钥；失败时不泄露密钥内容。
pub(crate) fn sync_write(account: &str, secret: &str) -> Result<(), String> {
    backend::write(SYNC_SERVICE, account, secret).map_err(|error| match error {
        CredentialError::Unavailable => unavailable_message(),
        _ => format!("无法保存密钥到 {}。", store_name()),
    })
}

/// 删除同步服务密钥；条目本就不存在时保持幂等成功。
pub(crate) fn sync_delete(account: &str) -> Result<(), String> {
    match backend::delete(SYNC_SERVICE, account) {
        Ok(()) | Err(CredentialError::NotFound) => Ok(()),
        Err(CredentialError::Unavailable) => Err(unavailable_message()),
        Err(CredentialError::Failed) => Err(sync_delete_failed_message()),
    }
}

/// 生成同步密钥移除失败的提示，保留 Windows 端既有文案。
fn sync_delete_failed_message() -> String {
    #[cfg(target_os = "windows")]
    {
        "无法移除 Windows 中的同步凭据。".into()
    }
    #[cfg(not(target_os = "windows"))]
    {
        format!("无法移除 {}中的同步凭据。", store_name())
    }
}

/// 注册 Android 凭据插件并保存其句柄，桌面平台无需额外初始化。
#[cfg(target_os = "android")]
pub fn init(app: &mut tauri::App) -> Result<(), Box<dyn std::error::Error>> {
    backend::init(app)
}

/// Windows 后端继续使用原有凭据管理器服务名与目标账号，确保历史条目可直接读取。
#[cfg(target_os = "windows")]
mod backend {
    use super::CredentialError;

    /// 打开指定服务与账号对应的 Windows 凭据条目。
    fn entry(service: &str, account: &str) -> Result<keyring::Entry, CredentialError> {
        keyring::Entry::new(service, account).map_err(|_| CredentialError::Unavailable)
    }

    /// 从 Windows 凭据管理器读取密钥。
    pub(super) fn read(service: &str, account: &str) -> Result<String, CredentialError> {
        entry(service, account)?
            .get_password()
            .map_err(|error| match error {
                keyring::Error::NoEntry => CredentialError::NotFound,
                _ => CredentialError::Failed,
            })
    }

    /// 向 Windows 凭据管理器写入密钥，写入失败时清理新槽位。
    pub(super) fn write(service: &str, account: &str, secret: &str) -> Result<(), CredentialError> {
        let entry = entry(service, account)?;
        match entry.set_password(secret) {
            Ok(()) => Ok(()),
            Err(_) => {
                let _ = entry.delete_credential();
                Err(CredentialError::Failed)
            }
        }
    }

    /// 删除 Windows 凭据条目，条目不存在时视为成功。
    pub(super) fn delete(service: &str, account: &str) -> Result<(), CredentialError> {
        match entry(service, account)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(_) => Err(CredentialError::Failed),
        }
    }
}

#[cfg(target_os = "linux")]
#[path = "linux.rs"]
mod backend;

/// Android 后端通过 Tauri 移动插件调用原生 AndroidKeyStore AES-GCM 加密存储。
#[cfg(target_os = "android")]
mod backend {
    use std::sync::OnceLock;

    use serde::{Deserialize, Serialize};
    use tauri::plugin::mobile::PluginInvokeError;
    use tauri::plugin::PluginHandle;
    use tauri::Wry;

    use super::CredentialError;

    /// Android 插件所在的 Kotlin 包名，与 MainActivity 同包。
    const ANDROID_PLUGIN_PACKAGE: &str = "app.beidanci.android";

    /// Android 凭据插件类名。
    const ANDROID_PLUGIN_CLASS: &str = "CredentialPlugin";

    /// 应用进程内唯一的 Android 凭据插件句柄。
    static HANDLE: OnceLock<PluginHandle<Wry>> = OnceLock::new();

    /// 传给 Android 插件的作用域参数。
    #[derive(Serialize)]
    struct ScopePayload<'a> {
        /// 凭据所属服务名。
        service: &'a str,
        /// 凭据所属目标账号或版本键。
        account: &'a str,
    }

    /// 传给 Android 插件的写入参数。
    #[derive(Serialize)]
    struct WritePayload<'a> {
        /// 凭据所属服务名。
        service: &'a str,
        /// 凭据所属目标账号或版本键。
        account: &'a str,
        /// 需要加密保存的明文凭据。
        secret: &'a str,
    }

    /// Android 插件读取成功时返回的载荷。
    #[derive(Deserialize)]
    struct ReadResponse {
        /// 解密后的明文凭据；缺失表示插件未返回内容。
        secret: Option<String>,
    }

    /// 注册 Android 凭据插件并把句柄保存到进程级状态。
    pub(super) fn init(app: &mut tauri::App) -> Result<(), Box<dyn std::error::Error>> {
        if HANDLE.get().is_some() {
            return Ok(());
        }
        let plugin: tauri::plugin::TauriPlugin<Wry> = tauri::plugin::Builder::new("credentials")
            .setup(|_app, api| {
                let handle =
                    api.register_android_plugin(ANDROID_PLUGIN_PACKAGE, ANDROID_PLUGIN_CLASS)?;
                HANDLE.set(handle).map_err(|_| {
                    std::io::Error::new(
                        std::io::ErrorKind::AlreadyExists,
                        "Android 凭据插件重复初始化。",
                    )
                })?;
                Ok(())
            })
            .build();
        app.handle().plugin(plugin)?;
        Ok(())
    }

    /// 取得已注册的 Android 凭据插件句柄。
    fn handle() -> Result<&'static PluginHandle<Wry>, CredentialError> {
        HANDLE.get().ok_or(CredentialError::Unavailable)
    }

    /// 将插件调用错误归类为缺失或后端故障，不透传原生错误文本。
    fn classify(error: PluginInvokeError) -> CredentialError {
        match error {
            PluginInvokeError::InvokeRejected(response)
                if response.code.as_deref() == Some("NOT_FOUND") =>
            {
                CredentialError::NotFound
            }
            _ => CredentialError::Failed,
        }
    }

    /// 调用 Android 插件读取并解密凭据。
    pub(super) fn read(service: &str, account: &str) -> Result<String, CredentialError> {
        let response: ReadResponse = handle()?
            .run_mobile_plugin("read", ScopePayload { service, account })
            .map_err(classify)?;
        response.secret.ok_or(CredentialError::NotFound)
    }

    /// 调用 Android 插件加密并原子写入凭据。
    pub(super) fn write(service: &str, account: &str, secret: &str) -> Result<(), CredentialError> {
        handle()?
            .run_mobile_plugin::<()>(
                "write",
                WritePayload {
                    service,
                    account,
                    secret,
                },
            )
            .map_err(classify)
    }

    /// 调用 Android 插件删除指定作用域的凭据文件。
    pub(super) fn delete(service: &str, account: &str) -> Result<(), CredentialError> {
        handle()?
            .run_mobile_plugin::<()>("delete", ScopePayload { service, account })
            .map_err(classify)
    }
}

/// 其他桌面平台不提供应用凭据存储，保持编译兼容并返回不可用。
#[cfg(not(any(target_os = "windows", target_os = "linux", target_os = "android")))]
mod backend {
    use super::CredentialError;

    /// 读取凭据在未支持的平台返回不可用。
    pub(super) fn read(_service: &str, _account: &str) -> Result<String, CredentialError> {
        Err(CredentialError::Unavailable)
    }

    /// 写入凭据在未支持的平台返回不可用。
    pub(super) fn write(
        _service: &str,
        _account: &str,
        _secret: &str,
    ) -> Result<(), CredentialError> {
        Err(CredentialError::Unavailable)
    }

    /// 删除凭据在未支持的平台返回不可用。
    pub(super) fn delete(_service: &str, _account: &str) -> Result<(), CredentialError> {
        Err(CredentialError::Unavailable)
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    /// 在独立 D-Bus 会话中验证语音和同步密钥的往返、替换与隔离。
    #[test]
    #[ignore = "需要独立的 D-Bus 会话和临时 Secret Service 存储"]
    fn isolated_secret_service_round_trip() {
        assert_eq!(
            std::env::var("BEIDANCI_TEST_SECRET_SERVICE").as_deref(),
            Ok("1"),
            "请在使用临时 Secret Service 存储的独立 D-Bus 会话中运行"
        );
        let account = format!("isolated-test-{}", uuid::Uuid::new_v4());
        assert_eq!(
            backend::read(SPEECH_SERVICE, &account),
            Err(CredentialError::NotFound)
        );

        speech_write(&account, "语音测试密钥").unwrap();
        assert_eq!(speech_read(&account).unwrap(), "语音测试密钥");
        assert_eq!(
            backend::read(SYNC_SERVICE, &account),
            Err(CredentialError::NotFound)
        );

        sync_write(&account, "同步测试密钥").unwrap();
        speech_write(&account, "替换后的测试密钥").unwrap();
        assert_eq!(speech_read(&account).unwrap(), "替换后的测试密钥");
        speech_delete(&account).unwrap();
        speech_delete(&account).unwrap();
        assert_eq!(
            backend::read(SPEECH_SERVICE, &account),
            Err(CredentialError::NotFound)
        );
        assert_eq!(sync_read(&account).unwrap(), "同步测试密钥");
        sync_delete(&account).unwrap();
        assert_eq!(
            backend::read(SYNC_SERVICE, &account),
            Err(CredentialError::NotFound)
        );
    }
}
