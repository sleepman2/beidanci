use std::path::PathBuf;

use super::appearance::{dark_mode_in, Mode};
use super::*;

/// 在真实文件上验证断点恢复和跨连接并发，退出测试时清理文件。
pub(super) struct TestDb {
    /// 测试专用 SQLite 文件的绝对路径。
    path: PathBuf,
}

impl TestDb {
    /// 建立每个测试独有的临时数据库位置。
    pub(super) fn new(label: &str) -> Self {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "beidanci-{label}-{}-{nonce}.sqlite3",
            std::process::id()
        ));
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .unwrap();
        Self { path }
    }

    /// 模拟应用启动时打开同一个数据库并运行初始化。
    pub(super) fn connect(&self) -> Connection {
        let conn = Connection::open(&self.path).unwrap();
        init(&conn).unwrap();
        conn
    }
}

impl Drop for TestDb {
    /// 清理此用例独占的文件。
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// 使用与页面提交一致的任务设置。
fn form(name: &str) -> Value {
    json!({"name": name, "batch": 20, "random": false, "spelling": true})
}

/// 构造一个具有完整字段的归一化英语词条。
fn word(word: &str) -> Value {
    json!({
        "key": word.to_lowercase(), "word": word, "phonetic": "", "uk": "", "meaning": "词义",
        "sentences": [], "phrases": [], "mnemonic": "", "definition": "",
    })
}

/// 构造一个携带未提交输入的题目断点。
fn session(mode: &str, key: &str) -> Value {
    let stage = if mode == "learn" { "spell" } else { "review" };
    json!({
        "mode": mode, "total": 1, "queue": [{"key": key, "stage": stage, "attempts": 1, "grade": 2}],
        "finished": 0, "mistakes": [key], "marked": 0, "revealed": true, "hint": true,
        "chosen": null, "draft": "未提交输入", "options": [],
    })
}

/// 生成测试日志使用的 Unix 毫秒时间。
fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
}

/// 模拟引擎在最后一道题提交的日志和 FSRS 复习进度。
fn completed(id: i64, key: &str, at: i64) -> Value {
    let due = at + 600_000;
    json!({
        "mode": "learn", "session": null,
        "log": {"taskId": id, "key": key, "mode": "learn", "grade": 3, "at": at, "complete": true},
        "progress": {"due": due, "card": {
            "due": due, "last_review": at, "stability": 1.25, "difficulty": 6.25,
            "elapsed_days": 0, "scheduled_days": 0, "learning_steps": 1, "reps": 1,
            "lapses": 0, "state": 1,
        }},
    })
}

/// 跨库导入按稳定标识匹配，重映射日志的本机主键并保留不同模式的题面。
#[test]
fn sync_preserves_cards_queues_and_local_log_ids() {
    let mut source = Connection::open_in_memory().unwrap();
    let mut other = Connection::open_in_memory().unwrap();
    init(&source).unwrap();
    init(&other).unwrap();
    let id = create_task_in(
        &mut source,
        form("晨读"),
        "词本",
        &[word("Apple"), word("Pear")],
    )
    .unwrap();
    let mut answer = completed(id, "apple", now_ms());
    answer["session"] = session("learn", "pear");
    save_step_in(&mut source, id, 0, answer.clone()).unwrap();
    let review = json!({"mode":"review", "session":session("review","apple")});
    save_step_in(&mut source, id, 1, review.clone()).unwrap();
    let original = sync::read(&mut source, "x").unwrap()["snapshot"].take();
    let old = create_task_in(&mut other, form("旧任务"), "词本", &[word("Pear")]).unwrap();
    delete_task_in(&other, old).unwrap();
    for _ in 0..2 {
        let revision = sync::read(&mut other, "x").unwrap()["revision"]
            .as_i64()
            .unwrap();
        sync::apply(&mut other, "x", revision, original.clone(), "first").unwrap();
        assert_eq!(sync::read(&mut other, "x").unwrap()["snapshot"], original);
    }
    let overview = overview_in(&mut other).unwrap();
    let local = overview["activeId"].as_i64().unwrap();
    assert_ne!(local, id);
    assert_eq!(overview["logs"].as_array().unwrap().len(), 1);
    assert_eq!(overview["logs"][0]["taskId"], local);
    let data = open_task_in(&mut other, local).unwrap();
    assert_eq!(data["learn"], answer["session"]);
    assert_eq!(data["review"], review["session"]);
    assert_eq!(data["progress"]["apple"], answer["progress"]);
    assert_eq!(data["words"], json!([word("Apple"), word("Pear")]));

    // 再次学习只追加新记录，随后恢复旧版本时一并回退日志、卡片和会话。
    save_step_in(&mut source, id, 2, completed(id, "pear", now_ms())).unwrap();
    let newer = sync::read(&mut source, "x").unwrap()["snapshot"].take();
    let empty = json!({"tasks":[], "mastered":[], "active":null});
    for snapshot in [newer, original, empty] {
        let revision = sync::read(&mut other, "x").unwrap()["revision"]
            .as_i64()
            .unwrap();
        sync::apply(&mut other, "x", revision, snapshot.clone(), "next").unwrap();
        assert_eq!(sync::read(&mut other, "x").unwrap()["snapshot"], snapshot);
    }
    assert_eq!(overview_in(&mut other).unwrap()["logs"], json!([]));
}

/// 回退旧版时仍可写入不含 UUID 的历史格式，新版再次启动时一次性补齐。
#[test]
fn sync_accepts_writes_from_previous_versions() {
    let db = TestDb::new("legacy-write");
    let conn = db.connect();
    conn.execute_batch("INSERT INTO tasks(name,book,batch,random,spelling)
            VALUES ('旧任务','词本',10,0,1);
        INSERT INTO logs(task_id, at, data)
            VALUES (1,1,'{\"taskId\":1,\"key\":\"apple\",\"mode\":\"learn\",\"grade\":3,\"at\":1,\"complete\":true}');").unwrap();
    conn.execute(
        "INSERT INTO words(task_id,position,word_key,data) VALUES (1,0,'apple',?1)",
        [word("Apple").to_string()],
    )
    .unwrap();
    drop(conn);
    let before = sync::read(&mut db.connect(), "x").unwrap();
    sync::validate(&before["snapshot"]).unwrap();
    assert_eq!(sync::read(&mut db.connect(), "x").unwrap(), before);
}

/// 旧库首次打开为日间，切换和重启后保留偏好与原有任务断点。
#[test]
fn remembers_display_mode_across_restarts() {
    let db = TestDb::new("appearance");
    let mut conn = db.connect();
    let id = create_task_in(&mut conn, form("学习"), "初中", &[word("Apple")]).unwrap();
    let change = json!({"mode": "learn", "session": session("learn", "apple")});
    save_step_in(&mut conn, id, 0, change).unwrap();
    let original = open_task_in(&mut conn, id).unwrap();
    // 仅在用例专用的临时库中模拟还没有外观设置表的旧版。
    conn.execute_batch("DROP TABLE appearance; DROP TABLE appearance_preferences;")
        .unwrap();
    drop(conn);

    let mut conn = db.connect();
    assert_eq!(dark_mode_in(&mut conn, None).unwrap(), Mode::Light);
    assert_eq!(dark_mode_in(&mut conn, Some(true)).unwrap(), Mode::Dark);
    drop(conn);

    let mut conn = db.connect();
    assert_eq!(dark_mode_in(&mut conn, None).unwrap(), Mode::Dark);
    assert_eq!(dark_mode_in(&mut conn, Some(true)).unwrap(), Mode::Dark);
    assert_eq!(dark_mode_in(&mut conn, Some(false)).unwrap(), Mode::Light);
    assert_eq!(dark_mode_in(&mut conn, None).unwrap(), Mode::Light);
    assert_eq!(open_task_in(&mut conn, id).unwrap(), original);
}

/// 重开数据库后恢复词序、学习与复习断点、活动任务和全局状态。
#[test]
fn reopens_full_task_state() {
    let db = TestDb::new("reopen");
    let mut conn = db.connect();
    let words = [word("Zebra"), word("Apple")];
    let id = create_task_in(&mut conn, form("第一轮"), "初中", &words).unwrap();
    let other = create_task_in(&mut conn, form("第二轮"), "初中", &[word("Apple")]).unwrap();
    assert_eq!(overview_in(&mut conn).unwrap()["activeId"], other);
    assert_eq!(open_task_in(&mut conn, id).unwrap()["version"], 0);
    let learn = session("learn", "zebra");
    let review = session("review", "apple");
    let mut change = completed(id, "apple", now_ms());
    change["session"] = learn.clone();
    change["mastered"] = json!({"key": "zebra", "value": true});
    assert_eq!(save_step_in(&mut conn, id, 0, change.clone()).unwrap(), 1);
    assert_eq!(
        save_step_in(
            &mut conn,
            id,
            1,
            json!({"mode": "review", "session": review})
        )
        .unwrap(),
        2
    );
    drop(conn);

    let mut conn = db.connect();
    let overview = overview_in(&mut conn).unwrap();
    assert_eq!(overview["activeId"], id);
    assert_eq!(overview["mastered"], json!(["zebra"]));
    assert_eq!(overview["logs"], json!([change["log"]]));
    let saved = open_task_in(&mut conn, id).unwrap();
    assert_eq!(
        saved["task"],
        json!({"id": id, "name": "第一轮", "book": "初中", "batch": 20,
        "random": false, "spelling": true})
    );
    assert_eq!(saved["words"], json!(words));
    assert_eq!(saved["progress"], json!({"apple": change["progress"]}));
    assert_eq!(saved["learn"], learn);
    assert_eq!(saved["review"], review);
    assert_eq!(saved["version"], 2);
}

/// 两个连接从同一版本提交时，只有先提交的答题影响会话、日志和复习进度。
#[test]
fn rejects_duplicate_and_stale_steps_across_connections() {
    let db = TestDb::new("concurrency");
    let mut first = db.connect();
    let mut second = db.connect();
    let id = create_task_in(&mut first, form("学习"), "初中", &[word("Apple")]).unwrap();
    let version = open_task_in(&mut second, id).unwrap()["version"]
        .as_i64()
        .unwrap();
    let change = completed(id, "apple", now_ms());
    assert_eq!(
        save_step_in(&mut first, id, version, change.clone()).unwrap(),
        version + 1
    );
    assert!(matches!(
        save_step_in(&mut first, id, version, change.clone()),
        Err(Error::VersionConflict)
    ));

    let mut stale = completed(id, "apple", now_ms() + 10);
    stale["session"] = session("learn", "apple");
    stale["mastered"] = json!({"key": "apple", "value": true});
    assert!(matches!(
        save_step_in(&mut second, id, version, stale),
        Err(Error::VersionConflict)
    ));
    let overview = overview_in(&mut second).unwrap();
    assert_eq!(overview["logs"], json!([change["log"]]));
    assert_eq!(overview["mastered"], json!([]));
    let saved = open_task_in(&mut second, id).unwrap();
    assert_eq!(saved["progress"], json!({"apple": change["progress"]}));
    assert_eq!(saved["learn"], Value::Null);
    assert_eq!(saved["version"], version + 1);
}

/// 整组设置与两个断点一起保存，重开后仍能恢复原题面和结算记录。
#[test]
fn reopens_resized_task_and_both_sessions() {
    let db = TestDb::new("resize-reopen");
    let mut conn = db.connect();
    let id = create_task_in(
        &mut conn,
        form("原任务"),
        "初中",
        &[word("Apple"), word("Pear"), word("Bird")],
    )
    .unwrap();
    let mut learn = session("learn", "pear");
    learn["total"] = json!(11);
    learn["finished"] = json!(9);
    learn["processedKeys"] = json!(["apple"]);
    learn["queue"]
        .as_array_mut()
        .unwrap()
        .push(session("learn", "bird")["queue"][0].clone());
    let mut answer = completed(id, "apple", now_ms());
    answer["session"] = learn.clone();
    save_step_in(&mut conn, id, 0, answer.clone()).unwrap();

    let mut review = session("review", "apple");
    review["total"] = json!(11);
    review["finished"] = json!(9);
    review["marked"] = json!(1);
    save_step_in(
        &mut conn,
        id,
        1,
        json!({"mode": "review", "session": review}),
    )
    .unwrap();
    let mut expected = open_task_in(&mut conn, id).unwrap();
    learn["total"] = json!(10);
    learn["queue"].as_array_mut().unwrap().truncate(1);
    review["total"] = json!(10);
    review["queue"] = json!([]);
    let form = json!({"name": "短组", "batch": 10, "random": true, "spelling": false});
    assert_eq!(
        resize_task_in(
            &mut conn,
            id,
            form,
            json!({"version": 2, "learn": learn, "review": review}),
        )
        .unwrap(),
        3
    );
    drop(conn);

    let mut conn = db.connect();
    expected["task"] = json!({"id": id, "name": "短组", "book": "初中", "batch": 10,
        "random": true, "spelling": false});
    expected["learn"] = learn;
    expected["review"] = review;
    expected["version"] = json!(3);
    assert_eq!(open_task_in(&mut conn, id).unwrap(), expected);
    assert_eq!(
        overview_in(&mut conn).unwrap()["logs"],
        json!([answer["log"]])
    );
}

/// 无效断点和过期版本均保留原配置与两个断点，校验通过后可以用当前版本重试。
#[test]
fn rejects_invalid_and_stale_resizes_without_partial_writes() {
    let db = TestDb::new("resize-conflict");
    let mut first = db.connect();
    let mut second = db.connect();
    let id = create_task_in(&mut first, form("学习"), "初中", &[word("Apple")]).unwrap();
    let before = task_snapshot_in(&mut second, id, false).unwrap();
    let mut form = form("短组");
    form["batch"] = json!(10);
    let learn = session("learn", "apple");
    let review = session("review", "apple");
    let mut foreign = learn.clone();
    foreign["processedKeys"] = json!(["bird"]);
    let mut invalid_batch = review.clone();
    invalid_batch["batch"] = json!(5);
    for invalid in [
        json!({"version": 0, "learn": learn, "review": invalid_batch}),
        json!({"version": 0, "learn": foreign, "review": null}),
        json!({"version": 0, "learn": learn}),
        json!({"version": 0, "learn": review, "review": review}),
        json!({"version": 0, "learn": learn, "review": session("review", "bird")}),
    ] {
        assert!(matches!(
            resize_task_in(&mut second, id, form.clone(), invalid),
            Err(Error::Invalid(_))
        ));
        assert_eq!(task_snapshot_in(&mut first, id, false).unwrap(), before);
    }

    save_step_in(
        &mut first,
        id,
        0,
        json!({"mode": "learn", "session": learn}),
    )
    .unwrap();
    let latest = task_snapshot_in(&mut first, id, false).unwrap();
    let resize = json!({"version": before["version"], "learn": null, "review": review});
    assert!(matches!(
        resize_task_in(&mut second, id, form.clone(), resize),
        Err(Error::VersionConflict)
    ));
    assert_eq!(task_snapshot_in(&mut second, id, false).unwrap(), latest);
    assert_eq!(
        resize_task_in(
            &mut second,
            id,
            form,
            json!({"version": latest["version"], "learn": null, "review": review}),
        )
        .unwrap(),
        2
    );
    assert!(matches!(
        save_step_in(
            &mut first,
            id,
            1,
            json!({"mode": "learn", "session": learn})
        ),
        Err(Error::VersionConflict)
    ));
    let saved = task_snapshot_in(&mut first, id, false).unwrap();
    assert_eq!(saved["task"]["batch"], 10);
    assert_eq!(saved["learn"], Value::Null);
    assert_eq!(saved["review"], review);
    assert_eq!(saved["version"], 2);
}

/// 读取和调组非活动任务均保留当前任务，普通打开仍会切换活动任务。
#[test]
fn resizes_inactive_task_without_activating_it() {
    let mut conn = Connection::open_in_memory().unwrap();
    init(&conn).unwrap();
    let id = create_task_in(&mut conn, form("待编辑"), "初中", &[word("Apple")]).unwrap();
    let active = create_task_in(&mut conn, form("当前"), "初中", &[word("Pear")]).unwrap();
    let snapshot = task_snapshot_in(&mut conn, id, false).unwrap();
    assert_eq!(snapshot["task"]["id"], id);
    assert_eq!(overview_in(&mut conn).unwrap()["activeId"], active);

    let mut form = form("短组");
    form["batch"] = json!(10);
    assert_eq!(
        resize_task_in(
            &mut conn,
            id,
            form,
            json!({"version": snapshot["version"], "learn": null, "review": null}),
        )
        .unwrap(),
        1
    );
    assert_eq!(overview_in(&mut conn).unwrap()["activeId"], active);
    assert_eq!(open_task_in(&mut conn, id).unwrap()["task"]["batch"], 10);
    assert_eq!(overview_in(&mut conn).unwrap()["activeId"], id);
}

/// 在日志和进度写入后强制 SQLite 失败，验证整笔提交回滚后仍可重试。
#[test]
fn rolls_back_a_failed_step_and_allows_retry() {
    let mut conn = Connection::open_in_memory().unwrap();
    init(&conn).unwrap();
    let id = create_task_in(&mut conn, form("学习"), "初中", &[word("Apple")]).unwrap();
    let before = open_task_in(&mut conn, id).unwrap();
    conn.execute_batch(
        "CREATE TEMP TRIGGER reject_mark BEFORE INSERT ON mastered
         BEGIN SELECT RAISE(ABORT, 'test write failure'); END;",
    )
    .unwrap();

    let mut change = completed(id, "apple", now_ms());
    change["session"] = session("learn", "apple");
    change["mastered"] = json!({"key": "apple", "value": true});
    assert!(matches!(
        save_step_in(&mut conn, id, 0, change.clone()),
        Err(Error::Sql(_))
    ));
    assert_eq!(open_task_in(&mut conn, id).unwrap(), before);
    let overview = overview_in(&mut conn).unwrap();
    assert_eq!(overview["logs"], json!([]));
    assert_eq!(overview["mastered"], json!([]));

    conn.execute_batch("DROP TRIGGER reject_mark").unwrap();
    assert_eq!(save_step_in(&mut conn, id, 0, change.clone()).unwrap(), 1);
    let overview = overview_in(&mut conn).unwrap();
    assert_eq!(overview["logs"], json!([change["log"]]));
    assert_eq!(overview["mastered"], json!(["apple"]));
}

/// 删除活动任务时清理其本地数据，熟词标记仍可在其他任务中取消。
#[test]
fn edits_and_deletes_tasks_without_touching_other_progress() {
    let mut conn = Connection::open_in_memory().unwrap();
    init(&conn).unwrap();
    let first = create_task_in(&mut conn, form("第一轮"), "初中", &[word("Apple")]).unwrap();
    let other = create_task_in(&mut conn, form("第二轮"), "另一本", &[word("Bird")]).unwrap();
    let mut first_change = completed(first, "apple", now_ms());
    first_change["mastered"] = json!({"key": "apple", "value": true});
    save_step_in(&mut conn, first, 0, first_change).unwrap();
    let other_change = completed(other, "bird", now_ms());
    save_step_in(&mut conn, other, 0, other_change.clone()).unwrap();
    let mut other_data = open_task_in(&mut conn, other).unwrap();
    edit_task_in(
        &conn,
        other,
        json!({"name": "新名称", "batch": 10, "random": true, "spelling": false}),
    )
    .unwrap();
    other_data["task"] = json!({"id": other, "name": "新名称", "book": "另一本", "batch": 10,
        "random": true, "spelling": false});
    assert_eq!(open_task_in(&mut conn, other).unwrap(), other_data);

    open_task_in(&mut conn, first).unwrap();
    delete_task_in(&conn, first).unwrap();
    delete_task_in(&conn, first).unwrap();
    assert!(matches!(
        open_task_in(&mut conn, first),
        Err(Error::TaskMissing)
    ));
    for table in ["words", "progress"] {
        let remaining: i64 = conn
            .query_row(
                &format!("SELECT COUNT(*) FROM {table} WHERE task_id = ?1"),
                [first],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(remaining, 0);
    }
    let overview = overview_in(&mut conn).unwrap();
    assert_eq!(overview["activeId"], Value::Null);
    assert_eq!(overview["tasks"], json!([other_data["task"]]));
    assert_eq!(overview["mastered"], json!(["apple"]));
    assert_eq!(overview["logs"], json!([other_change["log"]]));

    assert_eq!(
        save_step_in(
            &mut conn,
            other,
            1,
            json!({
                "mode": "learn", "session": null, "mastered": {"key": "apple", "value": false},
            })
        )
        .unwrap(),
        2
    );
    assert_eq!(overview_in(&mut conn).unwrap()["mastered"], json!([]));
    let saved = open_task_in(&mut conn, other).unwrap();
    assert_eq!(saved["progress"], other_data["progress"]);

    save_step_in(
        &mut conn,
        other,
        2,
        json!({
            "mode": "learn", "session": null, "mastered": {"key": "bird", "value": true},
        }),
    )
    .unwrap();
    delete_task_in(&conn, other).unwrap();
    let overview = overview_in(&mut conn).unwrap();
    assert_eq!(overview["tasks"], json!([]));
    assert_eq!(overview["mastered"], json!(["bird"]));
    remove_mastered_in(&conn, "bird").unwrap();
    remove_mastered_in(&conn, "bird").unwrap();
    assert_eq!(overview_in(&mut conn).unwrap()["mastered"], json!([]));
}

/// 入口拒绝重复词键、跨任务日志和未知单词，保留有效的未结算日志。
#[test]
fn validates_import_and_step_before_committing() {
    let mut conn = Connection::open_in_memory().unwrap();
    init(&conn).unwrap();
    let mut invalid_batch = form("批次无效");
    invalid_batch["batch"] = json!(5);
    let mut blank_meaning = word("Apple");
    blank_meaning["meaning"] = json!("　");
    assert!(matches!(
        create_task_in(&mut conn, invalid_batch.clone(), "初中", &[word("Apple")]),
        Err(Error::Invalid(_))
    ));
    assert!(matches!(
        create_task_in(&mut conn, form("空词本"), "初中", &[]),
        Err(Error::Invalid(_))
    ));
    assert!(matches!(
        create_task_in(&mut conn, form("空释义"), "初中", &[blank_meaning]),
        Err(Error::Invalid(_))
    ));
    assert!(matches!(
        create_task_in(
            &mut conn,
            form("重复"),
            "初中",
            &[word("Apple"), word("APPLE")]
        ),
        Err(Error::Invalid(_))
    ));
    assert_eq!(overview_in(&mut conn).unwrap()["tasks"], json!([]));
    let id = create_task_in(&mut conn, form("学习"), "初中", &[word("Apple")]).unwrap();
    assert!(matches!(
        edit_task_in(&conn, id, invalid_batch),
        Err(Error::Invalid(_))
    ));
    assert!(matches!(
        save_step_in(
            &mut conn,
            id,
            0,
            json!({
                "mode": "learn", "session": null, "mastered": {"key": "bird", "value": true},
            })
        ),
        Err(Error::Invalid(_))
    ));
    let now = now_ms();
    let mut invalid_date = completed(id, "apple", now);
    invalid_date["progress"]["card"]["last_review"] = json!("bad date");
    assert!(matches!(
        save_step_in(&mut conn, id, 0, invalid_date),
        Err(Error::Invalid(_))
    ));
    let mut mismatched = completed(id + 1, "apple", now);
    assert!(matches!(
        save_step_in(&mut conn, id, 0, mismatched.clone()),
        Err(Error::Invalid(_))
    ));
    assert!(matches!(
        save_step_in(&mut conn, id, 0, completed(id, "bird", now)),
        Err(Error::Invalid(_))
    ));

    mismatched["log"]["taskId"] = json!(id);
    mismatched["log"]["complete"] = json!(false);
    assert!(matches!(
        save_step_in(&mut conn, id, 0, mismatched.clone()),
        Err(Error::Invalid(_))
    ));
    mismatched.as_object_mut().unwrap().remove("progress");
    assert_eq!(
        save_step_in(&mut conn, id, 0, mismatched.clone()).unwrap(),
        1
    );
    assert_eq!(open_task_in(&mut conn, id).unwrap()["progress"], json!({}));
    assert_eq!(
        overview_in(&mut conn).unwrap()["logs"],
        json!([mismatched["log"]])
    );
}

/// 概览筛选旧日志，并稳定返回最近的答题记录。
#[test]
fn overview_filters_old_logs_and_orders_recent_answers() {
    let mut conn = Connection::open_in_memory().unwrap();
    init(&conn).unwrap();
    let id = create_task_in(
        &mut conn,
        form("学习"),
        "初中",
        &[word("Apple"), word("Bird")],
    )
    .unwrap();
    let now = now_ms();
    let old = completed(id, "apple", now - LOG_WINDOW_MS - 60_000);
    let earlier = completed(id, "apple", now - 60_000);
    let later = completed(id, "bird", now);
    save_step_in(&mut conn, id, 0, old).unwrap();
    save_step_in(&mut conn, id, 1, later.clone()).unwrap();
    save_step_in(&mut conn, id, 2, earlier.clone()).unwrap();
    assert_eq!(
        overview_in(&mut conn).unwrap()["logs"],
        json!([later["log"], earlier["log"]])
    );
}
