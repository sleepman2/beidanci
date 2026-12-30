mod platform;
mod speech;
mod storage;
mod sync;
mod update;

use std::sync::Mutex;
#[cfg(desktop)]
use tauri::AppHandle;
use tauri::Manager;

/// 学习记录、显示模式与发音偏好共用一个本地数据库。
pub struct Database(pub Mutex<rusqlite::Connection>);

/// 记录本次运行是否成功占用快捷键。
#[cfg(desktop)]
struct Hotkey(bool);

/// 页面注册退出处理后再交给它保存草稿，启动早期仍允许用户直接退出。
#[cfg(desktop)]
#[derive(Default)]
struct ExitHandler(std::sync::atomic::AtomicBool);

/// 监听器就绪后托盘退出先通知页面。
#[cfg(desktop)]
#[tauri::command]
fn exit_ready(handler: tauri::State<'_, ExitHandler>) {
    handler.0.store(true, std::sync::atomic::Ordering::Release);
}

/// 已保存现场并完成同步，或用户决定带着待同步记录退出。
#[cfg(desktop)]
#[tauri::command]
async fn finish_exit(app: AppHandle) {
    speech::local::shutdown().await;
    app.exit(0);
}

/// 托盘退出前展示同步确认窗口。
#[cfg(desktop)]
#[tauri::command]
fn show_sync_prompt(app: AppHandle) -> Result<(), String> {
    platform::desktop::show_sync_prompt(&app)
}

/// 将快捷键注册结果传给窗口。
#[cfg(desktop)]
#[tauri::command]
fn hotkey_enabled(state: tauri::State<'_, Hotkey>) -> bool {
    state.0
}

/// 启动桌面或移动端 Tauri 应用，移动端入口由 Tauri 宏导出。
#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let builder = tauri::Builder::default();
    #[cfg(desktop)]
    let builder = platform::desktop::configure(builder).manage(ExitHandler::default());

    let builder = builder
        .manage(sync::Pending::default())
        .plugin(tauri_plugin_opener::init())
        .setup(|app| {
            let dir = app.path().app_local_data_dir()?;
            std::fs::create_dir_all(&dir)?;
            // 只定位离线资源。首次点播在工作线程校验模型并创建会话。
            #[cfg(desktop)]
            let resources = app.path().resource_dir().ok();
            #[cfg(not(desktop))]
            let resources: Option<std::path::PathBuf> = None;
            let bundled = speech::local::pack::init(&dir, resources.as_deref());
            let mut conn = rusqlite::Connection::open(dir.join("vocabulary.db"))?;
            speech::initialize_bundled_mode(&mut conn, bundled)?;
            storage::init(&conn)?;
            // 旧版仅限制条数，首次升级时也要收紧音频预算。缓存表尚未创建时可直接继续。
            let _ = speech::trim_cache(&conn);
            app.manage(Database(Mutex::new(conn)));

            #[cfg(desktop)]
            platform::desktop::setup(app)?;

            #[cfg(target_os = "android")]
            {
                platform::credentials::init(app)?;
                sync::init_git(app.path().app_cache_dir()?);
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            #[cfg(desktop)]
            hotkey_enabled,
            #[cfg(desktop)]
            exit_ready,
            #[cfg(desktop)]
            finish_exit,
            #[cfg(desktop)]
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
            speech::synthesize,
            update::update_check,
            update::update_ignore
        ]);

    #[cfg(desktop)]
    let builder = builder.on_window_event(platform::desktop::on_window_event);

    builder
        .run(tauri::generate_context!())
        .expect("拾词启动失败");
}
