pub mod appearance;
mod input;
pub mod sync;
#[cfg(test)]
mod tests;

use std::collections::HashSet;
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{params, Connection, OptionalExtension, Row, TransactionBehavior};
use serde_json::{json, Map, Value};
use tauri::State;
use uuid::Uuid;

use self::input::{
    validate_mastered_key, validate_session, validate_words, Mode, Resize, TaskForm, ValidatedStep,
};
use crate::Database;

/// 概览最多查询最近九十天的日志，毫秒单位与前端一致。
const LOG_WINDOW_MS: i64 = 90 * 24 * 60 * 60 * 1_000;

/// 持久化操作统一保留业务错误与底层故障的区别。
type Result<T> = std::result::Result<T, Error>;

/// 内部保留错误类别，在 IPC 边界转换为中文消息。
#[derive(Debug)]
enum Error {
    /// 输入与共享契约不符。
    Invalid(&'static str),
    /// 调用方引用的任务已不存在。
    TaskMissing,
    /// 任务版本已由另一笔提交推进。
    VersionConflict,
    /// 已持久化数据无法解析，或序列化失败。
    Json(serde_json::Error),
    /// SQLite 无法完成这次操作。
    Sql(rusqlite::Error),
}

impl From<rusqlite::Error> for Error {
    /// 在事务内传播 SQLite 错误，交给事务析构回滚。
    fn from(error: rusqlite::Error) -> Self {
        Self::Sql(error)
    }
}

impl From<serde_json::Error> for Error {
    /// 将持久化 JSON 的编码错误转换为存储错误。
    fn from(error: serde_json::Error) -> Self {
        Self::Json(error)
    }
}

impl std::fmt::Display for Error {
    /// 保留可在应用内显示的中文错误上下文。
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Invalid(message) => f.write_str(message),
            Self::TaskMissing => f.write_str("学习任务不存在"),
            Self::VersionConflict => f.write_str("学习进度已更新，请重新打开任务后再试"),
            Self::Json(error) => write!(f, "读写学习数据失败：{error}"),
            Self::Sql(error) => write!(f, "读写本地数据库失败：{error}"),
        }
    }
}

/// 初始化本地表和级联关系，每次打开数据库时调用。
pub fn init(conn: &Connection) -> rusqlite::Result<()> {
    conn.pragma_update(None, "foreign_keys", true)?;
    let legacy = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'tasks')",
        [],
        |row| row.get::<_, bool>(0),
    )?;
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS tasks (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            name TEXT NOT NULL,
            book TEXT NOT NULL,
            batch INTEGER NOT NULL,
            random INTEGER NOT NULL,
            spelling INTEGER NOT NULL,
            version INTEGER NOT NULL DEFAULT 0,
            learn TEXT,
            review TEXT
        );
        CREATE TABLE IF NOT EXISTS app_state (
            id INTEGER PRIMARY KEY CHECK (id = 1),
            active_id INTEGER REFERENCES tasks(id) ON DELETE SET NULL
        );
        INSERT OR IGNORE INTO app_state (id) VALUES (1);
        CREATE TABLE IF NOT EXISTS appearance (
            id INTEGER PRIMARY KEY CHECK (id = 1),
            dark INTEGER NOT NULL CHECK (dark IN (0, 1))
        );
        CREATE TABLE IF NOT EXISTS appearance_preferences (
            id INTEGER PRIMARY KEY CHECK (id = 1),
            mode TEXT NOT NULL CHECK (mode IN ('light', 'dark', 'system')),
            themes TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS words (
            task_id INTEGER NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
            position INTEGER NOT NULL,
            word_key TEXT NOT NULL,
            data TEXT NOT NULL,
            PRIMARY KEY (task_id, position),
            UNIQUE (task_id, word_key)
        );
        CREATE TABLE IF NOT EXISTS progress (
            task_id INTEGER NOT NULL,
            word_key TEXT NOT NULL,
            data TEXT NOT NULL,
            PRIMARY KEY (task_id, word_key),
            FOREIGN KEY (task_id, word_key) REFERENCES words(task_id, word_key) ON DELETE CASCADE
        );
        CREATE TABLE IF NOT EXISTS logs (
            id INTEGER PRIMARY KEY,
            task_id INTEGER NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
            at INTEGER NOT NULL,
            data TEXT NOT NULL
        );
        CREATE INDEX IF NOT EXISTS logs_at ON logs (at, id);
        CREATE INDEX IF NOT EXISTS logs_task_id ON logs (task_id);
        CREATE TABLE IF NOT EXISTS mastered (
            word_key TEXT PRIMARY KEY NOT NULL
        );",
    )?;
    sync::init(conn, legacy)
}

/// 读取任务列表、活动任务、全局熟词及最近的练习日志。
#[tauri::command]
pub fn overview(db: State<'_, Database>) -> std::result::Result<Value, String> {
    with_database(db, overview_in)
}

/// 创建学习任务和词本快照，并将新任务设为活动任务。
#[tauri::command]
pub fn create_task(
    db: State<'_, Database>,
    form: Value,
    book: String,
    words: Vec<Value>,
) -> std::result::Result<i64, String> {
    with_database(db, |conn| create_task_in(conn, form, &book, &words))
}

/// 修改任务设置，传入调组载荷时同时保存两份断点并返回新版本。
#[tauri::command]
pub fn edit_task(
    db: State<'_, Database>,
    id: i64,
    form: Value,
    resize: Option<Value>,
) -> std::result::Result<Option<i64>, String> {
    with_database(db, |conn| match resize {
        Some(resize) => resize_task_in(conn, id, form, resize).map(Some),
        None => edit_task_in(conn, id, form).map(|()| None),
    })
}

/// 删除任务以及属于该任务的词本、进度、会话和日志。
#[tauri::command]
pub fn delete_task(db: State<'_, Database>, id: i64) -> std::result::Result<(), String> {
    with_database(db, |conn| delete_task_in(conn, id))
}

/// 取消单词的全局熟词标记，即使当前没有任何学习任务也可调用。
#[tauri::command]
pub fn remove_mastered(db: State<'_, Database>, key: String) -> std::result::Result<(), String> {
    with_database(db, |conn| {
        validate_mastered_key(&key)?;
        remove_mastered_in(conn, &key)
    })
}

/// 读取指定任务的持久化状态，默认将其设为活动任务。
#[tauri::command]
pub fn open_task(
    db: State<'_, Database>,
    id: i64,
    activate: Option<bool>,
) -> std::result::Result<Value, String> {
    with_database(db, |conn| match activate {
        Some(false) => task_snapshot_in(conn, id, false),
        _ => open_task_in(conn, id),
    })
}

/// 根据调用方读到的版本保存一次学习操作，并返回提交后的版本。
#[tauri::command]
pub fn save_step(
    db: State<'_, Database>,
    id: i64,
    version: i64,
    change: Value,
) -> std::result::Result<i64, String> {
    with_database(db, |conn| save_step_in(conn, id, version, change))
}

/// 获取 Tauri 管理的共享连接，并统一转换对前端可见的错误。
fn with_database<T>(
    db: State<'_, Database>,
    operation: impl FnOnce(&mut Connection) -> Result<T>,
) -> std::result::Result<T, String> {
    let mut conn = db
        .inner()
        .0
        .lock()
        .map_err(|_| "本地数据库暂不可用".to_owned())?;
    operation(&mut conn).map_err(|error| error.to_string())
}

/// 将两个查询共用的任务列映射为契约中的任务摘要。
fn read_task(row: &Row<'_>) -> rusqlite::Result<Value> {
    Ok(json!({
        "id": row.get::<_, i64>(0)?,
        "name": row.get::<_, String>(1)?,
        "book": row.get::<_, String>(2)?,
        "batch": row.get::<_, i64>(3)?,
        "random": row.get::<_, bool>(4)?,
        "spelling": row.get::<_, bool>(5)?,
    }))
}

/// 一次读取一列按查询顺序返回的 JSON 记录。
fn read_payloads(conn: &Connection, sql: &str, args: impl rusqlite::Params) -> Result<Vec<Value>> {
    let mut statement = conn.prepare(sql)?;
    let rows = statement.query_map(args, |row| row.get::<_, String>(0))?;
    rows.map(|row| Ok(serde_json::from_str(&row?)?)).collect()
}

/// 在同一个读事务中读取首页所需的数据。
fn overview_in(conn: &mut Connection) -> Result<Value> {
    let tx = conn.transaction()?;
    let tasks = {
        let mut statement =
            tx.prepare("SELECT id, name, book, batch, random, spelling FROM tasks ORDER BY id")?;
        let rows = statement.query_map([], read_task)?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    let active_id = tx.query_row("SELECT active_id FROM app_state WHERE id = 1", [], |row| {
        row.get::<_, Option<i64>>(0)
    })?;
    let mastered = {
        let mut statement = tx.prepare("SELECT word_key FROM mastered ORDER BY word_key")?;
        let rows = statement.query_map([], |row| row.get::<_, String>(0))?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64;
    let logs = read_payloads(
        &tx,
        "SELECT data FROM logs WHERE at >= ?1 ORDER BY at DESC, id DESC",
        [now_ms - LOG_WINDOW_MS],
    )?;
    tx.commit()?;
    Ok(json!({"tasks": tasks, "activeId": active_id, "mastered": mastered, "logs": logs}))
}

/// 验证词本后按导入顺序保存，活动任务指针随任务一起提交。
fn create_task_in(conn: &mut Connection, form: Value, book: &str, words: &[Value]) -> Result<i64> {
    let form = TaskForm::parse(form)?;
    if book.trim().is_empty() {
        return Err(Error::Invalid("词本标识不能为空"));
    }
    validate_words(words)?;

    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    tx.execute(
        "INSERT INTO tasks (uid, name, book, batch, random, spelling)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            Uuid::new_v4().to_string(),
            form.name,
            book,
            form.batch,
            form.random,
            form.spelling
        ],
    )?;
    let id = tx.last_insert_rowid();
    {
        let mut insert = tx.prepare(
            "INSERT INTO words (task_id, position, word_key, data) VALUES (?1, ?2, ?3, ?4)",
        )?;
        for (position, word) in words.iter().enumerate() {
            insert.execute(params![
                id,
                position as i64,
                word["key"].as_str(),
                word.to_string()
            ])?;
        }
    }
    tx.execute("UPDATE app_state SET active_id = ?1 WHERE id = 1", [id])?;
    tx.commit()?;
    Ok(id)
}

/// 单独修改任务设置，沿用旧调用的返回值与版本行为。
fn edit_task_in(conn: &Connection, id: i64, form: Value) -> Result<()> {
    let form = TaskForm::parse(form)?;
    let updated = conn.execute(
        "UPDATE tasks SET name = ?2, batch = ?3, random = ?4, spelling = ?5 WHERE id = ?1",
        params![id, form.name, form.batch, form.random, form.spelling],
    )?;
    if updated == 0 {
        return Err(Error::TaskMissing);
    }
    Ok(())
}

/// 调组与答题共用任务版本，避免用旧断点覆盖已提交的学习进度。
fn resize_task_in(conn: &mut Connection, id: i64, form: Value, resize: Value) -> Result<i64> {
    let form = TaskForm::parse(form)?;
    let resize = Resize::parse(resize)?;
    let mut keys = HashSet::new();
    for (mode, session) in [(Mode::Learn, &resize.learn), (Mode::Review, &resize.review)] {
        if !session.is_null() {
            validate_session(session, mode, &mut keys)?;
        }
    }
    let learn = (!resize.learn.is_null()).then(|| resize.learn.to_string());
    let review = (!resize.review.is_null()).then(|| resize.review.to_string());
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let next_version = tx
        .query_row(
            "UPDATE tasks SET name = ?3, batch = ?4, random = ?5, spelling = ?6,
             learn = ?7, review = ?8, version = version + 1
             WHERE id = ?1 AND version = ?2 RETURNING version",
            params![
                id,
                resize.version,
                form.name,
                form.batch,
                form.random,
                form.spelling,
                learn,
                review
            ],
            |row| row.get::<_, i64>(0),
        )
        .optional()?
        .ok_or(Error::VersionConflict)?;
    validate_task_word_keys(&tx, id, &keys)?;
    tx.commit()?;
    Ok(next_version)
}

/// 通过外键按任务级联删除，重复删除同一任务仍可成功。
fn delete_task_in(conn: &Connection, id: i64) -> Result<()> {
    conn.execute("DELETE FROM tasks WHERE id = ?1", [id])?;
    Ok(())
}

/// 删除一个已校验的熟词键，允许在会话事务内或独立执行。
fn remove_mastered_in(conn: &Connection, key: &str) -> Result<()> {
    conn.execute("DELETE FROM mastered WHERE word_key = ?1", [key])?;
    Ok(())
}

/// 打开任务时取得快照并记录活动任务。
fn open_task_in(conn: &mut Connection, id: i64) -> Result<Value> {
    task_snapshot_in(conn, id, true)
}

/// 编辑其他任务时用读事务取得快照，保留当前活动任务。
fn task_snapshot_in(conn: &mut Connection, id: i64, activate: bool) -> Result<Value> {
    let tx = if activate {
        conn.transaction_with_behavior(TransactionBehavior::Immediate)?
    } else {
        conn.transaction()?
    };
    let (task, version, learn, review) = tx
        .query_row(
            "SELECT id, name, book, batch, random, spelling, version, learn, review
             FROM tasks WHERE id = ?1",
            [id],
            |row| {
                Ok((
                    read_task(row)?,
                    row.get::<_, i64>(6)?,
                    row.get::<_, Option<String>>(7)?,
                    row.get::<_, Option<String>>(8)?,
                ))
            },
        )
        .optional()?
        .ok_or(Error::TaskMissing)?;
    let words = read_payloads(
        &tx,
        "SELECT data FROM words WHERE task_id = ?1 ORDER BY position",
        [id],
    )?;
    let mut progress = Map::new();
    {
        let mut statement = tx.prepare("SELECT word_key, data FROM progress WHERE task_id = ?1")?;
        let rows = statement.query_map([id], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        for row in rows {
            let (key, data) = row?;
            progress.insert(key, serde_json::from_str(&data)?);
        }
    }
    let learn = learn
        .as_deref()
        .map(serde_json::from_str::<Value>)
        .transpose()?;
    let review = review
        .as_deref()
        .map(serde_json::from_str::<Value>)
        .transpose()?;
    if activate {
        tx.execute("UPDATE app_state SET active_id = ?1 WHERE id = 1", [id])?;
    }
    tx.commit()?;
    Ok(
        json!({"task": task, "words": words, "progress": progress, "learn": learn,
        "review": review, "version": version}),
    )
}

/// 先校验输入形状，再在一个事务里推进版本、保存会话和写入增量数据。
fn save_step_in(conn: &mut Connection, id: i64, version: i64, change: Value) -> Result<i64> {
    let step = ValidatedStep::parse(id, change)?;
    let change = step.change;
    let session = (!change.session.is_null()).then(|| change.session.to_string());
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    // 以任务版本为更新条件，网络重试或并发提交无法重复写入已结算日志。
    let next_version = tx
        .query_row(
            "UPDATE tasks SET version = version + 1,
            learn = CASE WHEN ?3 = 'learn' THEN ?4 ELSE learn END,
            review = CASE WHEN ?3 = 'review' THEN ?4 ELSE review END
         WHERE id = ?1 AND version = ?2 RETURNING version",
            params![id, version, change.mode.as_str(), session],
            |row| row.get::<_, i64>(0),
        )
        .optional()?
        .ok_or(Error::VersionConflict)?;

    validate_task_word_keys(&tx, id, &step.keys)?;
    if let Some(log) = change.log {
        tx.execute(
            "INSERT INTO logs (task_id, uid, at, data) VALUES (?1, ?2, ?3, ?4)",
            params![
                id,
                Uuid::new_v4().to_string(),
                log.at,
                serde_json::to_string(&log)?
            ],
        )?;
        if let Some(progress) = change.progress {
            tx.execute(
                "INSERT INTO progress (task_id, word_key, data) VALUES (?1, ?2, ?3)
                 ON CONFLICT (task_id, word_key) DO UPDATE SET data = excluded.data",
                params![id, log.key, progress.to_string()],
            )?;
        }
    }
    if let Some(mark) = change.mastered {
        if mark.value {
            tx.execute(
                "INSERT OR IGNORE INTO mastered (word_key) VALUES (?1)",
                [&mark.key],
            )?;
        } else {
            remove_mastered_in(&tx, &mark.key)?;
        }
    }
    tx.commit()?;
    Ok(next_version)
}

/// 一次按任务单词键索引检查本次提交引用的所有单词归属。
fn validate_task_word_keys(conn: &Connection, id: i64, keys: &HashSet<String>) -> Result<()> {
    if keys.is_empty() {
        return Ok(());
    }
    let keys = serde_json::to_string(keys)?;
    let unknown = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM json_each(?2) AS requested
         LEFT JOIN words ON words.task_id = ?1 AND words.word_key = requested.value
         WHERE words.word_key IS NULL)",
        params![id, keys],
        |row| row.get::<_, bool>(0),
    )?;
    if unknown {
        return Err(Error::Invalid("学习记录包含不属于当前任务的单词"));
    }
    Ok(())
}
