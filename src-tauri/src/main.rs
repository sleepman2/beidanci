#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod speech;
mod storage;

use std::sync::Mutex;
use tauri::{
    menu::{Menu, MenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    AppHandle, Emitter, Manager, WindowEvent,
};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, ShortcutState};

/// 学习记录、显示模式与发音偏好共用一个本地数据库。
pub struct Database(pub Mutex<rusqlite::Connection>);

/// 记录本次运行是否成功占用快捷键，避免在冲突时显示错误提示。
struct Hotkey(bool);

/// 将快捷键注册结果传给窗口。
#[tauri::command]
fn hotkey_enabled(state: tauri::State<'_, Hotkey>) -> bool {
    state.0
}

/// 让普通启动始终回到应用，仅在显式切换时收起可见窗口。
fn activate(app: &AppHandle, toggle: bool) -> tauri::Result<()> {
    if let Some(window) = app.get_webview_window("main") {
        if toggle && window.is_visible()? && !window.is_minimized()? {
            window.hide()?;
            return window.emit("study-visible", false);
        }
        window.show()?;
        window.unminimize()?;
        window.emit("study-visible", true)?;
        window.set_focus()?;
    }
    Ok(())
}

/// 托盘左键快速切换，右键菜单提供完整退出入口。
fn create_tray(app: &tauri::App) -> tauri::Result<()> {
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
            "quit" => app.exit(0),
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

/// 启动时先处理重复实例，再打开当前用户的数据目录和学习窗口。
fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, args, _| {
            let _ = activate(app, args.iter().any(|arg| arg == "--toggle"));
        }))
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .setup(|app| {
            let dir = app.path().app_local_data_dir()?;
            std::fs::create_dir_all(&dir)?;
            let conn = rusqlite::Connection::open(dir.join("vocabulary.db"))?;
            storage::init(&conn)?;
            // 旧版仅限制条数，首次升级时也要收紧音频预算。缓存表尚未创建时可直接继续。
            let _ = speech::trim_cache(&conn);
            app.manage(Database(Mutex::new(conn)));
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
        })
        .on_window_event(|window, event| {
            // 收起窗口时保留题面，托盘菜单仍可显式退出进程。
            if let WindowEvent::CloseRequested { api, .. } = event {
                if window.hide().is_ok() {
                    api.prevent_close();
                    let _ = window.emit("study-visible", false);
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            hotkey_enabled,
            storage::appearance::dark_mode,
            storage::appearance::get_appearance,
            storage::appearance::save_appearance,
            storage::overview,
            storage::create_task,
            storage::edit_task,
            storage::delete_task,
            storage::open_task,
            storage::save_step,
            storage::remove_mastered,
            speech::get_speech,
            speech::save_speech,
            speech::test_speech,
            speech::list_voices,
            speech::synthesize
        ])
        .run(tauri::generate_context!())
        .expect("拾词启动失败");
}
