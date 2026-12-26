#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod speech;
mod storage;
mod sync;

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

/// 页面注册退出处理后再交给它保存草稿，启动早期仍允许用户直接退出。
#[derive(Default)]
struct ExitHandler(std::sync::atomic::AtomicBool);

/// 监听器就绪后托盘退出先通知页面。
#[tauri::command]
fn exit_ready(handler: tauri::State<'_, ExitHandler>) {
    handler.0.store(true, std::sync::atomic::Ordering::Release);
}

/// 已保存现场并完成同步，或用户决定带着待同步记录退出。
#[tauri::command]
fn finish_exit(app: AppHandle) {
    app.exit(0);
}

/// 托盘退出遇到超时或冲突时展示选择框，避免再次触发恢复同步。
#[tauri::command]
fn show_sync_prompt(app: AppHandle) -> Result<(), String> {
    if let Some(window) = app.get_webview_window("main") {
        window
            .show()
            .and_then(|_| window.unminimize())
            .and_then(|_| window.set_focus())
            .map_err(|e| e.to_string())?;
        let _ = window.emit("study-visible", true);
    }
    Ok(())
}

/// 将快捷键注册结果传给窗口。
#[tauri::command]
fn hotkey_enabled(state: tauri::State<'_, Hotkey>) -> bool {
    state.0
}

/// 让普通启动始终回到应用，仅在显式切换时收起可见窗口。
fn activate(app: &AppHandle, toggle: bool) -> tauri::Result<()> {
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

/// 启动时先处理重复实例，再打开当前用户的数据目录和学习窗口。
fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, args, _| {
            let _ = activate(app, args.iter().any(|arg| arg == "--toggle"));
        }))
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .manage(ExitHandler::default())
        .manage(sync::Pending::default())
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
                    let _ = window.emit("sync-trigger", "hide");
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            hotkey_enabled,
            exit_ready,
            finish_exit,
            show_sync_prompt,
            sync::sync_status,
            sync::sync_configure,
            sync::sync_disconnect,
            sync::sync_prepare,
            sync::sync_finish,
            sync::sync_cancel,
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
