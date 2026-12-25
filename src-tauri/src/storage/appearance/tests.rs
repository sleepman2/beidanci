use serde_json::json;

use super::*;
use crate::storage::tests::TestDb;

/// 日间自定义主题的稳定测试 ID。
const LIGHT_ID: &str = "d9428888-122b-4f47-8d9c-a00e3d51ab01";

/// 夜间自定义主题的稳定测试 ID。
const DARK_ID: &str = "d9428888-122b-4f47-8d9c-a00e3d51ab02";

/// 按 IPC 协议构造一份包含两组自定义选择的草稿。
fn draft() -> Value {
    json!({
        "mode": "system",
        "light": LIGHT_ID,
        "dark": DARK_ID,
        "custom": [
            {"id": LIGHT_ID, "name": "  晴空 🌤  ", "base": "sky", "colors": {"accent": "#A1B2C3"}},
            {"id": DARK_ID, "name": "夜航", "base": "ocean", "colors": {"heroText": "#b2c3d4"}}
        ]
    })
}

/// 从与 Tauri 输入相同的 JSON 结构保存偏好。
fn save(conn: &mut Connection, payload: Value) -> Result<()> {
    save_appearance_in(conn, serde_json::from_value(payload)?)
}

/// 检查调用方实际收到的外观快照。
fn load(conn: &Connection) -> Value {
    serde_json::to_value(get_appearance_in(conn).unwrap()).unwrap()
}

/// 读取旧版仍使用的布尔列。
fn legacy_dark(conn: &Connection) -> bool {
    conn.query_row("SELECT dark FROM appearance WHERE id = 1", [], |row| {
        row.get(0)
    })
    .unwrap()
}

/// 旧库中的两种布尔设置都映射到对应的明暗模式及两组默认主题。
#[test]
fn upgrades_legacy_appearance() {
    for (dark, mode) in [(false, "light"), (true, "dark")] {
        let db = TestDb::new("appearance-upgrade");
        let conn = db.connect();
        conn.execute_batch("DROP TABLE appearance_preferences")
            .unwrap();
        conn.execute("INSERT INTO appearance (id, dark) VALUES (1, ?1)", [dark])
            .unwrap();
        drop(conn);

        let conn = db.connect();
        assert_eq!(
            load(&conn),
            json!({"mode": mode, "light": "shici-light", "dark": "shici-dark", "custom": []})
        );
        assert_eq!(legacy_dark(&conn), dark);
    }
}

/// 跟随系统和自定义覆盖重开后仍可读，旧调用只切换模式。
#[test]
fn reopens_custom_appearance_and_supports_legacy_writes() {
    let db = TestDb::new("appearance-reopen");
    let mut conn = db.connect();
    let mut expected = draft();
    save(&mut conn, expected.clone()).unwrap();
    assert!(!legacy_dark(&conn));
    drop(conn);

    let mut conn = db.connect();
    expected["custom"][0]["name"] = json!("晴空 🌤");
    assert_eq!(load(&conn), expected);
    assert_eq!(dark_mode_in(&mut conn, None).unwrap(), Mode::System);
    assert_eq!(load(&conn), expected);
    assert_eq!(dark_mode_in(&mut conn, Some(true)).unwrap(), Mode::Dark);
    expected["mode"] = json!("dark");
    assert_eq!(load(&conn), expected);
    assert!(legacy_dark(&conn));

    // 模拟恢复默认后提交的完整草稿，自定义主题仍保留。
    expected["mode"] = json!("light");
    expected["light"] = json!("shici-light");
    expected["dark"] = json!("shici-dark");
    save(&mut conn, expected.clone()).unwrap();
    assert_eq!(load(&conn), expected);
    assert!(!legacy_dark(&conn));

    // 先选中两组自定义主题，再提交删除日间主题后的完整草稿。
    expected["light"] = json!(LIGHT_ID);
    expected["dark"] = json!(DARK_ID);
    save(&mut conn, expected.clone()).unwrap();
    assert_eq!(load(&conn), expected);
    expected["custom"].as_array_mut().unwrap().remove(0);
    expected["light"] = json!("shici-light");
    save(&mut conn, expected.clone()).unwrap();
    assert_eq!(load(&conn), expected);
}

/// 读取时只替换失效的日间引用，保留夜间选择及其主题，且可再保存。
#[test]
fn recovers_only_damaged_themes_and_selections() {
    let db = TestDb::new("appearance-partial-recovery");
    let mut conn = db.connect();
    save(&mut conn, draft()).unwrap();

    let expected = json!({
        "mode": "system", "light": "shici-light", "dark": DARK_ID,
        "custom": [draft()["custom"][1].clone()]
    });
    for (path, value) in [
        ("/light", json!("missing")),
        ("/light", json!(null)),
        ("/custom/0/base", json!(DARK_ID)),
        ("/custom/0/colors/accent", json!("#123")),
        ("/custom/0/colors/accent", json!(123)),
    ] {
        let mut damaged = draft();
        *damaged.pointer_mut(path).unwrap() = value;
        let mut recovered = expected.clone();
        if path == "/light" {
            let mut good = draft()["custom"][0].clone();
            good["name"] = json!("晴空 🌤");
            recovered["custom"].as_array_mut().unwrap().insert(0, good);
        }
        let snapshot = damaged.as_object_mut().unwrap();
        snapshot.remove("mode");
        let json = serde_json::to_string(snapshot).unwrap();
        conn.execute("UPDATE appearance_preferences SET themes = ?1", [json])
            .unwrap();

        let read_back = load(&conn);
        assert_eq!(read_back, recovered, "{path}");
        save(&mut conn, read_back).unwrap();
        assert_eq!(load(&conn), recovered, "{path}");
    }
}

/// 完全无法解析的主题快照保留原模式并使用两组默认主题。
#[test]
fn keeps_original_mode_when_snapshot_is_unreadable() {
    let db = TestDb::new("appearance-unreadable");
    let mut conn = db.connect();
    for (mode, damaged) in [("system", "'{bad json'"), ("dark", "X'80'")] {
        let mut payload = draft();
        payload["mode"] = json!(mode);
        save(&mut conn, payload).unwrap();
        conn.execute_batch(&format!(
            "UPDATE appearance_preferences SET themes = {damaged}"
        ))
        .unwrap();

        assert_eq!(
            load(&conn),
            json!({"mode": mode, "light": "shici-light", "dark": "shici-dark", "custom": []})
        );
        assert_eq!(legacy_dark(&conn), mode == "dark");
    }
}

/// 非法草稿整体拒绝，原快照和旧版布尔列均保留。
#[test]
fn rejects_invalid_drafts_without_changing_persisted_preferences() {
    let db = TestDb::new("appearance-invalid");
    let mut conn = db.connect();
    let mut baseline = draft();
    baseline["mode"] = json!("dark");
    save(&mut conn, baseline).unwrap();
    let expected = load(&conn);
    let long_name = "🌤".repeat(33);

    for (path, invalid) in [
        ("/mode", json!("auto")),
        ("/light", json!("missing")),
        ("/light", json!("dusk")),
        ("/dark", json!(LIGHT_ID)),
        ("/custom/0/id", json!("not-a-uuid")),
        (
            "/custom/0/id",
            json!("d9428888-122b-1f47-8d9c-a00e3d51ab01"),
        ),
        (
            "/custom/0/id",
            json!("d9428888-122b-4f47-7d9c-a00e3d51ab01"),
        ),
        ("/custom/0/id", json!(DARK_ID)),
        ("/custom/0/name", json!("　 ")),
        ("/custom/0/name", json!(long_name)),
        ("/custom/0/base", json!(DARK_ID)),
        ("/custom/0/colors", json!({"success": "#ABCDEF"})),
        ("/custom/0/colors", json!({"accent": "#ABCDEF00"})),
        ("/custom/0/colors", json!({"accent": "#ABCDEG"})),
        ("/custom/0/colors", json!({"accent": null})),
    ] {
        let mut invalid_draft = draft();
        *invalid_draft.pointer_mut(path).unwrap() = invalid;
        assert!(save(&mut conn, invalid_draft).is_err(), "{path}");
        assert_eq!(load(&conn), expected);
        assert!(legacy_dark(&conn));
    }

    let mut valid = draft();
    valid["custom"][0]["name"] = json!(format!("　{} ", "🌤".repeat(32)));
    save(&mut conn, valid).unwrap();
    assert_eq!(load(&conn)["custom"][0]["name"], json!("🌤".repeat(32)));
}

/// 旧表更新失败时回滚已写入的快照，清除故障后可重试同一草稿。
#[test]
fn rolls_back_both_appearance_writes() {
    let db = TestDb::new("appearance-rollback");
    let mut conn = db.connect();
    save(&mut conn, draft()).unwrap();
    let before = load(&conn);
    conn.execute_batch(
        "CREATE TRIGGER fail_legacy_theme BEFORE UPDATE OF dark ON appearance
         BEGIN SELECT RAISE(ABORT, 'test failure'); END;",
    )
    .unwrap();
    let mut change = draft();
    change["mode"] = json!("dark");
    change["light"] = json!("paper");
    assert!(matches!(
        save(&mut conn, change.clone()),
        Err(Error::Sql(_))
    ));
    drop(conn);

    let mut conn = db.connect();
    assert_eq!(load(&conn), before);
    assert!(!legacy_dark(&conn));
    conn.execute_batch("DROP TRIGGER fail_legacy_theme")
        .unwrap();
    save(&mut conn, change).unwrap();
    assert_eq!(load(&conn)["mode"], "dark");
    assert_eq!(load(&conn)["light"], "paper");
    assert!(legacy_dark(&conn));
}

/// 原生模式映射与 IPC 三种模式一致，跟随系统清空覆盖。
#[test]
fn maps_all_modes_to_native_theme() {
    assert_eq!(Mode::Light.native_theme(), Some(Theme::Light));
    assert_eq!(Mode::Dark.native_theme(), Some(Theme::Dark));
    assert_eq!(Mode::System.native_theme(), None);
}
