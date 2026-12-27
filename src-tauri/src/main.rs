#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

/// 启动桌面与移动端共用的 Tauri 应用入口。
fn main() {
    beidanci_lib::run();
}
