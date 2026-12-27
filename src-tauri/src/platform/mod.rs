#[cfg(desktop)]
pub mod desktop;

/// 桌面与 Android 共用凭据接口，Android 启动时完成本机凭据存储初始化。
pub mod credentials;

/// 根据当前目标平台同步原生窗口主题，移动端只保留应用内主题。
pub(crate) fn set_native_theme<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    theme: Option<tauri::Theme>,
) {
    #[cfg(desktop)]
    {
        app.set_theme(theme);
    }
    #[cfg(not(desktop))]
    {
        let _ = (app, theme);
    }
}
