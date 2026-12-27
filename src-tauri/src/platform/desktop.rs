use tauri::{
    menu::{Menu, MenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    AppHandle, Emitter, Manager, Runtime, WindowEvent,
};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, ShortcutState};

use crate::{ExitHandler, Hotkey};

/// 注册桌面端单实例与全局快捷键插件，保持单实例插件先于其他插件初始化。
pub fn configure<R: Runtime>(builder: tauri::Builder<R>) -> tauri::Builder<R> {
    builder
        .plugin(tauri_plugin_single_instance::init(|app, args, _| {
            let _ = activate(app, args.iter().any(|arg| arg == "--toggle"));
        }))
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
}

/// 在桌面启动阶段创建托盘并注册唤起窗口的全局快捷键。
pub fn setup<R: Runtime>(app: &mut tauri::App<R>) -> tauri::Result<()> {
    create_tray(app)?;
    let registered = app
        .global_shortcut()
        .on_shortcut("Ctrl+Alt+B", |app, _, event| {
            if event.state == ShortcutState::Pressed {
                let _ = activate(app, true);
            }
        });
    app.manage(Hotkey(registered.is_ok()));
    Ok(())
}

/// 桌面窗口关闭时隐藏到托盘，保留题面并通知前端暂停。
pub fn on_window_event<R: Runtime>(window: &tauri::Window<R>, event: &WindowEvent) {
    // 收起窗口时保留题面，托盘菜单仍可显式退出进程。
    if let WindowEvent::CloseRequested { api, .. } = event {
        if window.hide().is_ok() {
            api.prevent_close();
            let _ = window.emit("study-visible", false);
            let _ = window.emit("sync-trigger", "hide");
        }
    }
}

/// 同步弹窗在桌面端恢复主窗口并通知页面，保持原有置前行为。
pub fn show_sync_prompt<R: Runtime>(app: &AppHandle<R>) -> Result<(), String> {
    if let Some(window) = app.get_webview_window("main") {
        window
            .show()
            .and_then(|_| window.unminimize())
            .and_then(|_| window.set_focus())
            .map_err(|error| error.to_string())?;
        let _ = window.emit("study-visible", true);
    }
    Ok(())
}

/// 让普通启动始终回到应用，仅在显式切换时收起可见窗口。
fn activate<R: Runtime>(app: &AppHandle<R>, toggle: bool) -> tauri::Result<()> {
    if let Some(window) = app.get_webview_window("main") {
        let hidden = !window.is_visible()?;
        if toggle && !hidden && !window.is_minimized()? {
            window.hide()?;
            window.emit("sync-trigger", "hide")?;
            return window.emit("study-visible", false);
        }
        window.show()?;
        window.unminimize()?;
        window.emit("study-visible", true)?;
        if hidden {
            window.emit("sync-trigger", "show")?;
        }
        window.set_focus()?;
    }
    Ok(())
}

/// 托盘左键快速切换，右键菜单提供完整退出入口。
fn create_tray<R: Runtime>(app: &tauri::App<R>) -> tauri::Result<()> {
    let show = MenuItem::with_id(app, "show", "打开拾词", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "退出拾词", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&show, &quit])?;
    TrayIconBuilder::new()
        .tooltip("拾词")
        .icon(app.default_window_icon().expect("缺少应用图标").clone())
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id.as_ref() {
            "show" => {
                let _ = activate(app, false);
            }
            "quit" => {
                let ready = app
                    .state::<ExitHandler>()
                    .0
                    .load(std::sync::atomic::Ordering::Acquire);
                if !ready || app.emit_to("main", "sync-trigger", "exit").is_err() {
                    app.exit(0);
                }
            }
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if matches!(
                event,
                TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                }
            ) {
                let _ = activate(tray.app_handle(), true);
            }
        })
        .build(app)?;
    Ok(())
}
