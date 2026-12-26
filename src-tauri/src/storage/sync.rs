use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{params, Connection, OptionalExtension, Transaction, TransactionBehavior, MAIN_DB};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use uuid::Uuid;

use super::input::{
    validate_mastered_key, validate_progress, validate_session, validate_words, Mode, TaskForm,
};
use super::Error;

/// 同步数据层内部沿用存储模块统一错误类型。
type DbResult<T> = std::result::Result<T, Error>;

/// 跨设备同步的完整快照。
#[derive(Clone, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Snapshot {
    /// 所有本机任务的可同步状态。
    tasks: Vec<SyncTask>,
    /// 当前活动任务的稳定标识。
    active: Option<String>,
    /// 跨任务共享的熟词标识集合。
    mastered: Vec<String>,
}

/// 单个任务的跨设备状态，不包含本机自增主键。
#[derive(Clone, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SyncTask {
    /// 任务跨设备稳定的 UUID。
    uid: String,
    /// 任务显示名称。
    name: String,
    /// 导入时记录的词本名称。
    book: String,
    /// 每组学习词数。
    batch: i64,
    /// 是否随机抽取未学词。
    random: bool,
    /// 是否启用拼写题。
    spelling: bool,
    /// 按原始顺序保存的词条。
    words: Vec<Value>,
    /// 新词学习会话断点。
    learn: Option<Value>,
    /// 到期复习会话断点。
    review: Option<Value>,
    /// 以单词键索引的 FSRS 复习状态。
    progress: BTreeMap<String, Value>,
    /// 该任务全部历史答题日志。
    logs: Vec<SyncLog>,
}

/// 带稳定 UUID 的单条答题日志。
#[derive(Clone, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SyncLog {
    /// 日志跨设备去重使用的 UUID。
    uid: String,
    /// 被回答的单词键。
    key: String,
    /// 作答所属的学习或复习模式。
    mode: Mode,
    /// 本次自评等级。
    grade: u8,
    /// 答题 Unix 毫秒时间。
    at: i64,
    /// 该词是否在本轮完成结算。
    complete: bool,
}

/// 本机日志 JSON 中与同步有关的字段，忽略其中保存的本地 taskId。
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoredLog {
    /// 被回答的单词键。
    key: String,
    /// 作答所属的学习或复习模式。
    mode: Mode,
    /// 本次自评等级。
    grade: u8,
    /// 答题 Unix 毫秒时间。
    at: i64,
    /// 该词是否在本轮完成结算。
    complete: bool,
}

/// 校验目标标识非空；目标原文作为独立同步配置的隔离键。
fn validate_target(target: &str) -> DbResult<()> {
    if target.trim().is_empty() {
        return Err(Error::Invalid("同步目标不能为空"));
    }
    Ok(())
}

/// 生成当前 Unix 毫秒时间，供最近同步时间落库。
fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

/// 判断字符串是否为标准小写 UUID v4，和前端 randomUUID 输出一致。
fn valid_uid(uid: &str) -> bool {
    Uuid::try_parse(uid).is_ok_and(|id| {
        id.get_version_num() == 4
            && id.get_variant() == uuid::Variant::RFC4122
            && id.to_string() == uid
    })
}

/// Serde 已拒绝未知字段，额外要求可空字段存在，以区分显式清空和截断的快照。
fn parse_snapshot(value: &Value) -> DbResult<Snapshot> {
    if value.get("active").is_none()
        || value["tasks"].as_array().is_some_and(|tasks| {
            tasks
                .iter()
                .any(|task| task.get("learn").is_none() || task.get("review").is_none())
        })
    {
        return Err(Error::Invalid("同步数据字段不完整"));
    }
    let snapshot =
        Snapshot::deserialize(value).map_err(|_| Error::Invalid("同步快照格式不正确"))?;
    let mut task_uids = HashSet::new();
    let mut log_uids = HashSet::new();

    for task in &snapshot.tasks {
        if !valid_uid(&task.uid) || !task_uids.insert(task.uid.clone()) {
            return Err(Error::Invalid("同步任务 uid 无效或重复"));
        }
        let form = json!({
            "name": &task.name,
            "batch": task.batch,
            "random": task.random,
            "spelling": task.spelling,
        });
        TaskForm::parse(form)?;
        if task.book.trim().is_empty() {
            return Err(Error::Invalid("同步任务的词本标识不能为空"));
        }
        validate_words(&task.words)?;

        let mut word_keys = HashSet::new();
        for word in &task.words {
            let key = word["key"]
                .as_str()
                .ok_or(Error::Invalid("同步词条缺少单词键"))?;
            word_keys.insert(key.to_owned());
        }

        for (session, mode) in [(&task.learn, Mode::Learn), (&task.review, Mode::Review)] {
            let Some(session) = session else {
                continue;
            };
            let mut keys = HashSet::new();
            validate_session(session, mode, &mut keys)?;
            if !keys.is_subset(&word_keys) {
                return Err(Error::Invalid("同步会话引用了不属于当前任务的单词"));
            }
            // 恢复复习队列时引擎需要根据记忆卡判断是否到期。
            if mode == Mode::Review
                && session["queue"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|item| !task.progress.contains_key(item["key"].as_str().unwrap()))
            {
                return Err(Error::Invalid("复习队列中的单词缺少记忆卡"));
            }
        }

        for (key, progress) in &task.progress {
            if !word_keys.contains(key) {
                return Err(Error::Invalid("同步进度包含不属于当前任务的单词"));
            }
            validate_progress(progress)?;
        }

        for log in &task.logs {
            if !valid_uid(&log.uid) || !log_uids.insert(log.uid.clone()) {
                return Err(Error::Invalid("同步日志 uid 无效或重复"));
            }
            if !word_keys.contains(&log.key) {
                return Err(Error::Invalid("同步日志包含不属于当前任务的单词"));
            }
            if !(1..=4).contains(&log.grade) || log.at < 0 {
                return Err(Error::Invalid("答题日志的评分或时间无效"));
            }
        }
    }

    if let Some(active) = &snapshot.active {
        if !task_uids.contains(active) {
            return Err(Error::Invalid("同步活动任务不存在"));
        }
    }

    let mut mastered = HashSet::new();
    for key in &snapshot.mastered {
        validate_mastered_key(key)?;
        if !mastered.insert(key.as_str()) {
            return Err(Error::Invalid("同步熟词列表包含重复单词"));
        }
    }

    Ok(snapshot)
}

/// 从 SQLite 组装当前完整快照；一次分组读取避免逐任务查询。
fn read_current_snapshot(conn: &Connection) -> DbResult<Snapshot> {
    let raw_tasks = {
        let mut statement = conn.prepare(
            "SELECT id, uid, name, book, batch, random, spelling, learn, review
             FROM tasks ORDER BY uid",
        )?;
        let rows = statement.query_map([], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, i64>(4)?,
                row.get::<_, bool>(5)?,
                row.get::<_, bool>(6)?,
                row.get::<_, Option<String>>(7)?,
                row.get::<_, Option<String>>(8)?,
            ))
        })?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };

    let active_id = conn
        .query_row("SELECT active_id FROM app_state WHERE id = 1", [], |row| {
            row.get::<_, Option<i64>>(0)
        })
        .optional()?
        .flatten();

    let mastered = {
        let mut statement = conn.prepare("SELECT word_key FROM mastered ORDER BY word_key")?;
        let rows = statement.query_map([], |row| row.get::<_, String>(0))?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };

    let mut words_by_task = HashMap::<i64, Vec<Value>>::new();
    {
        let mut statement =
            conn.prepare("SELECT task_id, data FROM words ORDER BY task_id, position")?;
        let rows = statement.query_map([], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
        })?;
        for row in rows {
            let (task_id, data) = row?;
            words_by_task
                .entry(task_id)
                .or_default()
                .push(serde_json::from_str(&data)?);
        }
    }

    let mut progress_by_task = HashMap::<i64, BTreeMap<String, Value>>::new();
    {
        let mut statement = conn
            .prepare("SELECT task_id, word_key, data FROM progress ORDER BY task_id, word_key")?;
        let rows = statement.query_map([], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        })?;
        for row in rows {
            let (task_id, key, data) = row?;
            progress_by_task
                .entry(task_id)
                .or_default()
                .insert(key, serde_json::from_str(&data)?);
        }
    }

    let mut logs_by_task = HashMap::<i64, Vec<SyncLog>>::new();
    {
        let mut statement =
            conn.prepare("SELECT task_id, uid, data FROM logs ORDER BY task_id, at, uid")?;
        let rows = statement.query_map([], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        })?;
        for row in rows {
            let (task_id, uid, data) = row?;
            let stored: StoredLog = serde_json::from_str(&data)?;
            logs_by_task.entry(task_id).or_default().push(SyncLog {
                uid,
                key: stored.key,
                mode: stored.mode,
                grade: stored.grade,
                at: stored.at,
                complete: stored.complete,
            });
        }
    }

    let uid_by_id = raw_tasks
        .iter()
        .map(|task| (task.0, task.1.clone()))
        .collect::<HashMap<_, _>>();
    let tasks = raw_tasks
        .into_iter()
        .map(
            |(id, uid, name, book, batch, random, spelling, learn, review)| {
                let learn = learn
                    .as_deref()
                    .map(serde_json::from_str::<Value>)
                    .transpose()?;
                let review = review
                    .as_deref()
                    .map(serde_json::from_str::<Value>)
                    .transpose()?;
                Ok(SyncTask {
                    uid,
                    name,
                    book,
                    batch,
                    random,
                    spelling,
                    words: words_by_task.remove(&id).unwrap_or_default(),
                    learn,
                    review,
                    progress: progress_by_task.remove(&id).unwrap_or_default(),
                    logs: logs_by_task.remove(&id).unwrap_or_default(),
                })
            },
        )
        .collect::<DbResult<Vec<_>>>()?;

    Ok(Snapshot {
        tasks,
        active: active_id.and_then(|id| uid_by_id.get(&id).cloned()),
        mastered,
    })
}

/// 读取指定目标的本机快照、基线与增量状态。
fn read_inner(conn: &mut Connection, target: &str) -> DbResult<Value> {
    validate_target(target)?;
    let tx = conn.transaction()?;
    let snapshot = read_current_snapshot(&tx)?;
    let revision = tx.query_row("SELECT revision FROM sync_state WHERE id = 1", [], |row| {
        row.get::<_, i64>(0)
    })?;
    let target_state = tx
        .query_row(
            "SELECT base, synced_revision, last_sync FROM sync_targets WHERE target = ?1",
            [target],
            |row| {
                Ok((
                    row.get::<_, Option<String>>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, Option<i64>>(2)?,
                ))
            },
        )
        .optional()?;
    tx.commit()?;

    let (base_json, synced_revision, last_sync) = target_state.unwrap_or((None, 0, None));
    let base = base_json
        .as_deref()
        .map(serde_json::from_str::<Value>)
        .transpose()?;
    let pending = (revision - synced_revision).max(0);
    Ok(json!({
        "snapshot": snapshot,
        "base": base,
        "revision": revision,
        "pending": pending,
        "lastSync": last_sync,
    }))
}

/// 公开读取入口，将内部错误转换为前端可展示的中文消息。
pub fn read(conn: &mut Connection, target: &str) -> Result<serde_json::Value, String> {
    read_inner(conn, target).map_err(|error| error.to_string())
}

/// 校验远端下载或上传前的完整快照，所有写入入口复用同一套规则。
pub fn validate(snapshot: &Value) -> Result<(), String> {
    parse_snapshot(snapshot)
        .map(|_| ())
        .map_err(|error| error.to_string())
}

/// 将任务会话与进度 Option 编码为 SQLite 可空文本。
fn encode_session(value: &Option<Value>) -> DbResult<Option<String>> {
    value
        .as_ref()
        .map(serde_json::to_string)
        .transpose()
        .map_err(Into::into)
}

/// 读取本机任务主键与稳定 UID 的对应关系。
fn read_local_tasks(conn: &Connection) -> DbResult<Vec<(i64, String)>> {
    let mut statement = conn.prepare("SELECT id, uid FROM tasks ORDER BY id")?;
    let rows = statement.query_map([], |row| {
        Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
    })?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

/// 同步题面时复用原词本，正常追加答题只写新增日志和变化的记忆卡。
fn update_task_children(
    tx: &Transaction<'_>,
    task_id: i64,
    task: &SyncTask,
    old: Option<&SyncTask>,
) -> DbResult<()> {
    let replace_words = old.is_some_and(|previous| previous.words != task.words);
    if replace_words {
        tx.execute("DELETE FROM progress WHERE task_id = ?1", [task_id])?;
        tx.execute("DELETE FROM words WHERE task_id = ?1", [task_id])?;
    }
    if old.is_none() || replace_words {
        let mut insert_word = tx.prepare(
            "INSERT INTO words (task_id, position, word_key, data) VALUES (?1, ?2, ?3, ?4)",
        )?;
        for (position, word) in task.words.iter().enumerate() {
            let key = word["key"]
                .as_str()
                .ok_or(Error::Invalid("同步词条缺少单词键"))?;
            insert_word.execute(params![task_id, position as i64, key, word.to_string()])?;
        }
    }

    {
        let previous = old.filter(|_| !replace_words).map(|task| &task.progress);
        if let Some(previous) = previous {
            let mut delete = tx.prepare("DELETE FROM progress WHERE task_id=?1 AND word_key=?2")?;
            for key in previous
                .keys()
                .filter(|key| !task.progress.contains_key(*key))
            {
                delete.execute(params![task_id, key])?;
            }
        }
        let mut insert_progress = tx.prepare(
            "INSERT OR REPLACE INTO progress (task_id, word_key, data) VALUES (?1, ?2, ?3)",
        )?;
        for (key, progress) in &task.progress {
            if previous.and_then(|cards| cards.get(key)) == Some(progress) {
                continue;
            }
            insert_progress.execute(params![task_id, key, progress.to_string()])?;
        }
    }

    {
        // 恢复旧版本或补入更早的离线日志时，按时间顺序重建该任务的历史。
        let previous = old.map_or(&[][..], |task| task.logs.as_slice());
        let added = if let Some(tail) = task.logs.strip_prefix(previous) {
            tail
        } else {
            tx.execute("DELETE FROM logs WHERE task_id = ?1", [task_id])?;
            &task.logs
        };
        let mut insert_log =
            tx.prepare("INSERT INTO logs (task_id, uid, at, data) VALUES (?1, ?2, ?3, ?4)")?;
        for log in added {
            let data = json!({
                "taskId": task_id,
                "key": &log.key,
                "mode": log.mode,
                "grade": log.grade,
                "at": log.at,
                "complete": log.complete,
            });
            insert_log.execute(params![task_id, &log.uid, log.at, data.to_string()])?;
        }
    }

    Ok(())
}

/// 在调用方事务内应用完整合并快照，并保留同 UID 任务的本机主键。
fn apply_snapshot(tx: &Transaction<'_>, incoming: &Snapshot, current: &Snapshot) -> DbResult<()> {
    let current_tasks = current
        .tasks
        .iter()
        .map(|task| (task.uid.as_str(), task))
        .collect::<HashMap<_, _>>();
    let local_tasks = read_local_tasks(tx)?;
    let mut local_by_uid = local_tasks
        .iter()
        .map(|(id, uid)| (uid.clone(), *id))
        .collect::<HashMap<_, _>>();

    for task in &incoming.tasks {
        let learn = encode_session(&task.learn)?;
        let review = encode_session(&task.review)?;
        if let Some(task_id) = local_by_uid.get(task.uid.as_str()).copied() {
            let old = current_tasks.get(task.uid.as_str()).copied();
            if old == Some(task) {
                continue;
            }
            tx.execute(
                "UPDATE tasks
                 SET name = ?2, book = ?3, batch = ?4, random = ?5, spelling = ?6,
                     learn = ?7, review = ?8, version = version + 1
                 WHERE id = ?1",
                params![
                    task_id,
                    &task.name,
                    &task.book,
                    task.batch,
                    task.random,
                    task.spelling,
                    learn.as_deref(),
                    review.as_deref(),
                ],
            )?;
            update_task_children(tx, task_id, task, old)?;
        } else {
            tx.execute(
                "INSERT INTO tasks
                    (uid, name, book, batch, random, spelling, learn, review)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    &task.uid,
                    &task.name,
                    &task.book,
                    task.batch,
                    task.random,
                    task.spelling,
                    learn.as_deref(),
                    review.as_deref(),
                ],
            )?;
            let task_id = tx.last_insert_rowid();
            local_by_uid.insert(task.uid.clone(), task_id);
            update_task_children(tx, task_id, task, None)?;
        }
    }

    let incoming_uids = incoming
        .tasks
        .iter()
        .map(|task| task.uid.as_str())
        .collect::<HashSet<_>>();
    for (task_id, uid) in &local_tasks {
        if !incoming_uids.contains(uid.as_str()) {
            tx.execute("DELETE FROM tasks WHERE id = ?1", [task_id])?;
        }
    }

    let local_mastered = current
        .mastered
        .iter()
        .map(String::as_str)
        .collect::<BTreeSet<_>>();
    let incoming_mastered = incoming
        .mastered
        .iter()
        .map(String::as_str)
        .collect::<BTreeSet<_>>();
    for key in local_mastered.difference(&incoming_mastered) {
        tx.execute("DELETE FROM mastered WHERE word_key = ?1", params![*key])?;
    }
    for key in incoming_mastered.difference(&local_mastered) {
        tx.execute("INSERT INTO mastered (word_key) VALUES (?1)", params![*key])?;
    }

    let active_id = incoming
        .active
        .as_deref()
        .and_then(|uid| local_by_uid.get(uid).copied());
    let current_active = tx
        .query_row("SELECT active_id FROM app_state WHERE id = 1", [], |row| {
            row.get::<_, Option<i64>>(0)
        })
        .optional()?
        .flatten();
    if current_active != active_id {
        tx.execute(
            "UPDATE app_state SET active_id = ?1 WHERE id = 1",
            params![active_id],
        )?;
    }

    Ok(())
}

/// 网络发布前和本地提交时分别检查，避免冲突选择覆盖更新的学习记录。
pub(crate) fn check_revision(conn: &Connection, revision: i64) -> Result<(), String> {
    ensure_revision(conn, revision).map_err(|error| error.to_string())
}

/// 在同一连接或写入事务内读取学习版本。
fn ensure_revision(conn: &Connection, revision: i64) -> DbResult<()> {
    let current: i64 =
        conn.query_row("SELECT revision FROM sync_state WHERE id = 1", [], |row| {
            row.get(0)
        })?;
    if current != revision {
        return Err(Error::Invalid("同步数据已在本机更新，请重新合并后再应用"));
    }
    Ok(())
}

/// 校验修订号后原子应用合并结果，更新目标基线、时间并清空该目标待同步计数。
fn apply_inner(
    conn: &mut Connection,
    target: &str,
    revision: i64,
    snapshot: Value,
    fingerprint: &str,
) -> DbResult<()> {
    validate_target(target)?;
    let parsed = parse_snapshot(&snapshot)?;
    let baseline_json = serde_json::to_string(&snapshot)?;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    ensure_revision(&tx, revision)?;
    let current = read_current_snapshot(&tx)?;
    if current != parsed {
        apply_snapshot(&tx, &parsed, &current)?;
    }
    let synced_revision =
        tx.query_row("SELECT revision FROM sync_state WHERE id = 1", [], |row| {
            row.get::<_, i64>(0)
        })?;
    tx.execute(
        "INSERT INTO sync_targets (target, base, synced_revision, last_sync, manifest)
         VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT(target) DO UPDATE SET
             base = excluded.base,
             manifest = excluded.manifest,
             synced_revision = excluded.synced_revision,
             last_sync = excluded.last_sync",
        params![
            target,
            baseline_json,
            synced_revision,
            now_ms(),
            fingerprint
        ],
    )?;
    tx.commit()?;
    Ok(())
}

/// 公开应用入口，同一事务内校验并发修订并写入合并结果。
pub fn apply(
    conn: &mut Connection,
    target: &str,
    revision: i64,
    snapshot: Value,
    fingerprint: &str,
) -> Result<(), String> {
    apply_inner(conn, target, revision, snapshot, fingerprint).map_err(|error| error.to_string())
}

/// 两端均未改变时只更新时间，避免每次打开或收起窗口都读取整本词书。
pub fn confirm_unchanged(
    conn: &Connection,
    target: &str,
    fingerprint: &str,
) -> Result<bool, String> {
    conn.execute(
        "UPDATE sync_targets SET last_sync=?3 WHERE target=?1 AND manifest=?2
         AND synced_revision=(SELECT revision FROM sync_state WHERE id=1)",
        params![target, fingerprint, now_ms()],
    )
    .map(|count| count == 1)
    .map_err(|error| error.to_string())
}

/// 只读查询指定目标的待同步数量与最近同步时间。
fn status_inner(conn: &Connection, target: &str) -> DbResult<Value> {
    validate_target(target)?;
    let (pending, last_sync) = conn.query_row(
        "SELECT state.revision - COALESCE(target.synced_revision, 0), target.last_sync
         FROM sync_state AS state
         LEFT JOIN sync_targets AS target ON target.target = ?1
         WHERE state.id = 1",
        [target],
        |row| Ok((row.get::<_, i64>(0)?, row.get::<_, Option<i64>>(1)?)),
    )?;
    Ok(json!({
        "pending": pending.max(0),
        "lastSync": last_sync,
    }))
}

/// 公开状态入口，供设置页和后台同步判断是否需要上传。
pub fn status(conn: &Connection, target: &str) -> Result<serde_json::Value, String> {
    status_inner(conn, target).map_err(|error| error.to_string())
}

/// 判断迁移表是否已经记录第 1 版同步结构。
fn migration_applied(conn: &Connection) -> rusqlite::Result<bool> {
    let table_exists = conn.query_row(
        "SELECT EXISTS(
            SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'sync_migrations'
        )",
        [],
        |row| row.get::<_, bool>(0),
    )?;
    if !table_exists {
        return Ok(false);
    }
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sync_migrations WHERE version = 1)",
        [],
        |row| row.get(0),
    )
}

/// 在修改旧库结构前备份真实文件数据库，内存数据库无需落盘备份。
fn backup_database(conn: &Connection) -> rusqlite::Result<Option<String>> {
    let Some(path) = conn.path().filter(|path| !path.is_empty()) else {
        return Ok(None);
    };
    let backup_path = format!("{path}.pre-sync-v1.bak");
    conn.backup(MAIN_DB, &backup_path, None)?;
    Ok(Some(backup_path))
}

/// 检查指定表是否已有某列，供可重复执行的迁移使用。
fn has_column(tx: &Transaction<'_>, table: &str, column: &str) -> rusqlite::Result<bool> {
    let sql = format!("PRAGMA table_info({table})");
    let mut statement = tx.prepare(&sql)?;
    let rows = statement.query_map([], |row| row.get::<_, String>(1))?;
    for name in rows {
        if name? == column {
            return Ok(true);
        }
    }
    Ok(false)
}

/// 首次升级或回退后打开数据库时，只处理尚无同步标识的旧记录。
fn assign_missing_ids(tx: &Transaction<'_>) -> rusqlite::Result<()> {
    for table in ["tasks", "logs"] {
        let mut query = tx.prepare(&format!(
            "SELECT id FROM {table} WHERE uid IS NULL OR uid = ''"
        ))?;
        let ids = query
            .query_map([], |row| row.get::<_, i64>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut update = tx.prepare(&format!("UPDATE {table} SET uid = ?1 WHERE id = ?2"))?;
        for id in ids {
            update.execute(params![Uuid::new_v4().to_string(), id])?;
        }
    }
    Ok(())
}

/// 首次打开数据库时迁移稳定 UID、同步状态表和变更触发器。
pub(super) fn init(conn: &Connection, legacy: bool) -> rusqlite::Result<()> {
    if migration_applied(conn)? {
        // 旧版本仍能离线创建任务和答题，回到新版时补齐这些记录的稳定标识。
        let tx = conn.unchecked_transaction()?;
        assign_missing_ids(&tx)?;
        return tx.commit();
    }
    let backup_path = if legacy { backup_database(conn)? } else { None };

    let tx = conn.unchecked_transaction()?;
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS sync_state (
            id INTEGER PRIMARY KEY CHECK (id = 1),
            revision INTEGER NOT NULL
        );
        CREATE TABLE IF NOT EXISTS sync_history (
            target TEXT NOT NULL, id TEXT NOT NULL, at INTEGER NOT NULL,
            data BLOB NOT NULL, PRIMARY KEY(target,id)
        );
        CREATE TABLE IF NOT EXISTS sync_targets (
            target TEXT PRIMARY KEY,
            base TEXT,
            manifest TEXT NOT NULL,
            synced_revision INTEGER NOT NULL DEFAULT 0,
            last_sync INTEGER
        );
        CREATE TABLE IF NOT EXISTS sync_migrations (
            version INTEGER PRIMARY KEY,
            name TEXT NOT NULL,
            applied_at INTEGER NOT NULL,
            backup_path TEXT
        );",
    )?;

    if !has_column(&tx, "tasks", "uid")? {
        tx.execute_batch("ALTER TABLE tasks ADD COLUMN uid TEXT;")?;
    }
    if !has_column(&tx, "logs", "uid")? {
        tx.execute_batch("ALTER TABLE logs ADD COLUMN uid TEXT;")?;
    }

    assign_missing_ids(&tx)?;

    // 词本随任务创建，日志和卡片随学习版本提交。按任务变更计数，避免逐词更新同一行。
    tx.execute_batch(
        "CREATE UNIQUE INDEX IF NOT EXISTS sync_tasks_uid_index ON tasks(uid);
        CREATE UNIQUE INDEX IF NOT EXISTS sync_logs_uid_index ON logs(uid);

        CREATE TRIGGER IF NOT EXISTS sync_tasks_insert
        AFTER INSERT ON tasks
        BEGIN
            UPDATE sync_state SET revision = revision + 1 WHERE id = 1;
        END;
        CREATE TRIGGER IF NOT EXISTS sync_tasks_delete
        AFTER DELETE ON tasks
        BEGIN
            UPDATE sync_state SET revision = revision + 1 WHERE id = 1;
        END;
        CREATE TRIGGER IF NOT EXISTS sync_tasks_update
        AFTER UPDATE OF uid, name, book, batch, random, spelling, learn, review, version ON tasks
        WHEN OLD.uid IS NOT NEW.uid
            OR OLD.version IS NOT NEW.version
            OR OLD.name IS NOT NEW.name
            OR OLD.book IS NOT NEW.book
            OR OLD.batch IS NOT NEW.batch
            OR OLD.random IS NOT NEW.random
            OR OLD.spelling IS NOT NEW.spelling
            OR OLD.learn IS NOT NEW.learn
            OR OLD.review IS NOT NEW.review
        BEGIN
            UPDATE sync_state SET revision = revision + 1 WHERE id = 1;
        END;

        CREATE TRIGGER IF NOT EXISTS sync_app_state_update
        AFTER UPDATE OF active_id ON app_state
        WHEN OLD.active_id IS NOT NEW.active_id
        BEGIN
            UPDATE sync_state SET revision = revision + 1 WHERE id = 1;
        END;

        CREATE TRIGGER IF NOT EXISTS sync_mastered_insert
        AFTER INSERT ON mastered
        BEGIN
            UPDATE sync_state SET revision = revision + 1 WHERE id = 1;
        END;
        CREATE TRIGGER IF NOT EXISTS sync_mastered_delete
        AFTER DELETE ON mastered
        BEGIN
            UPDATE sync_state SET revision = revision + 1 WHERE id = 1;
        END;",
    )?;

    let has_existing_data: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM tasks)
            OR EXISTS(SELECT 1 FROM logs)
            OR EXISTS(SELECT 1 FROM mastered)
            OR EXISTS(SELECT 1 FROM app_state WHERE active_id IS NOT NULL)",
        [],
        |row| row.get(0),
    )?;
    let initial_revision = i64::from(has_existing_data);
    tx.execute(
        "INSERT OR IGNORE INTO sync_state (id, revision) VALUES (1, ?1)",
        [initial_revision],
    )?;
    tx.execute(
        "INSERT INTO sync_migrations (version, name, applied_at, backup_path)
         VALUES (1, 'offline-sync-v1', ?1, ?2)",
        params![now_ms(), backup_path.as_deref()],
    )?;
    tx.commit()
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::storage::{create_task_in, edit_task_in, init, open_task_in};

    /// 构造与页面导入一致的词条测试数据。
    fn word(word: &str) -> Value {
        json!({
            "key": word.to_lowercase(),
            "word": word,
            "phonetic": "",
            "uk": "",
            "meaning": "词义",
            "sentences": [],
            "phrases": [],
            "mnemonic": "",
            "definition": "",
        })
    }

    /// 构造可创建任务的默认表单。
    fn form(name: &str) -> Value {
        json!({
            "name": name,
            "batch": 20,
            "random": false,
            "spelling": true,
        })
    }

    /// 构造一个合法的任务快照对象。
    fn task_snapshot(uid: &str, name: &str) -> Value {
        json!({
            "uid": uid,
            "name": name,
            "book": "词本",
            "batch": 20,
            "random": false,
            "spelling": true,
            "words": [word("Apple")],
            "learn": null,
            "review": null,
            "progress": {},
            "logs": [],
        })
    }

    /// 构造一个合法的空快照对象。
    fn empty_snapshot() -> Value {
        json!({"tasks": [], "active": null, "mastered": []})
    }

    /// 构造一个仅包含指定任务的合法快照对象。
    fn snapshot_with(task: Value, active: Option<&str>, mastered: Vec<&str>) -> Value {
        json!({
            "tasks": [task],
            "active": active,
            "mastered": mastered,
        })
    }

    /// 构造一条最小合法答题日志。
    fn sync_log(uid: &str, at: i64) -> Value {
        json!({
            "uid": uid,
            "key": "apple",
            "mode": "learn",
            "grade": 3,
            "at": at,
            "complete": true,
        })
    }

    /// 验证外部快照的字段、UUID、词条引用及既有校验规则。
    #[test]
    fn validates_external_snapshot_with_existing_rules() {
        assert!(validate(&empty_snapshot()).is_ok());

        let task_uid = Uuid::new_v4().to_string();
        let log_uid = Uuid::new_v4().to_string();
        let mut task = task_snapshot(&task_uid, "第一轮");
        task["logs"] = json!([sync_log(&log_uid, 100)]);
        let valid = snapshot_with(task.clone(), Some(&task_uid), vec!["apple"]);
        assert!(validate(&valid).is_ok());

        assert!(validate(&json!({"tasks": [], "active": null})).is_err());
        assert!(validate(&json!({
            "tasks": [], "active": null, "mastered": [], "extra": true
        }))
        .is_err());

        let mut invalid_uid = task.clone();
        invalid_uid["uid"] = json!("apple-task");
        assert!(validate(&snapshot_with(invalid_uid, None, vec![])).is_err());

        let mut missing_active = snapshot_with(task.clone(), None, vec![]);
        missing_active["active"] = json!(Uuid::new_v4().to_string());
        assert!(validate(&missing_active).is_err());

        let mut duplicate_log = task.clone();
        duplicate_log["logs"] = json!([sync_log(&log_uid, 100), sync_log(&log_uid, 200)]);
        assert!(validate(&snapshot_with(duplicate_log, None, vec![])).is_err());

        let mut unknown_word = task.clone();
        unknown_word["logs"] = json!([{
            "uid": Uuid::new_v4().to_string(),
            "key": "bird",
            "mode": "learn",
            "grade": 3,
            "at": 100,
            "complete": true,
        }]);
        assert!(validate(&snapshot_with(unknown_word, None, vec![])).is_err());

        let mut invalid_progress = task.clone();
        invalid_progress["progress"] = json!({"apple": {"due": 1, "card": {}}});
        assert!(validate(&snapshot_with(invalid_progress, None, vec![])).is_err());

        let mut duplicate_mastered = snapshot_with(task, None, vec!["apple", "apple"]);
        assert!(validate(&duplicate_mastered).is_err());
        duplicate_mastered["mastered"] = json!([" Apple "]);
        assert!(validate(&duplicate_mastered).is_err());
    }

    /// 无变化应用只推进时间和基线，并保留本机任务主键与版本。
    #[test]
    fn applies_noop_without_rebuilding_and_preserves_local_ids() {
        let mut conn = Connection::open_in_memory().unwrap();
        init(&conn).unwrap();
        let task_id = create_task_in(&mut conn, form("第一轮"), "词本", &[word("Apple")]).unwrap();
        let before_open = read(&mut conn, "webdav-a").unwrap();
        let revision_before = before_open["revision"].as_i64().unwrap();

        // 重复打开当前活动任务不改变快照，不应增加同步修订和待同步数量。
        open_task_in(&mut conn, task_id).unwrap();
        let after_open = status(&conn, "webdav-a").unwrap();
        assert_eq!(after_open["pending"].as_i64().unwrap(), revision_before);
        assert_eq!(
            read(&mut conn, "webdav-a").unwrap()["revision"].as_i64(),
            Some(revision_before)
        );

        let snapshot = before_open["snapshot"].clone();
        apply(
            &mut conn,
            "webdav-a",
            revision_before,
            snapshot.clone(),
            "first",
        )
        .unwrap();
        let after = read(&mut conn, "webdav-a").unwrap();
        assert_eq!(after["snapshot"], snapshot);
        assert_eq!(after["base"], snapshot);
        assert_eq!(after["revision"].as_i64(), Some(revision_before));
        assert_eq!(after["pending"], 0);
        assert!(after["lastSync"].as_i64().is_some());
        assert_eq!(open_task_in(&mut conn, task_id).unwrap()["version"], 0);
        assert_eq!(
            open_task_in(&mut conn, task_id).unwrap()["task"]["id"],
            task_id
        );
    }

    /// 同步期间发生本机写入时用旧修订号应用会被拒绝且不覆盖新状态。
    #[test]
    fn rejects_stale_revision_and_tracks_changes_per_target() {
        let mut conn = Connection::open_in_memory().unwrap();
        init(&conn).unwrap();
        let task_id = create_task_in(&mut conn, form("第一轮"), "词本", &[word("Apple")]).unwrap();
        let first = read(&mut conn, "target-a").unwrap();
        let revision = first["revision"].as_i64().unwrap();
        let snapshot = first["snapshot"].clone();
        apply(&mut conn, "target-a", revision, snapshot.clone(), "first").unwrap();
        assert!(confirm_unchanged(&conn, "target-a", "first").unwrap());
        assert!(!confirm_unchanged(&conn, "target-a", "other").unwrap());
        assert_eq!(status(&conn, "target-a").unwrap()["pending"], 0);

        let next_form = json!({
            "name": "第二轮",
            "batch": 10,
            "random": true,
            "spelling": false,
        });
        edit_task_in(&conn, task_id, next_form).unwrap();
        let changed = read(&mut conn, "target-a").unwrap();
        let changed_snapshot = changed["snapshot"].clone();
        let changed_revision = changed["revision"].as_i64().unwrap();
        assert!(
            status(&conn, "target-a").unwrap()["pending"]
                .as_i64()
                .unwrap()
                > 0
        );

        assert!(!confirm_unchanged(&conn, "target-a", "first").unwrap());
        assert!(apply(&mut conn, "target-a", revision, snapshot, "first").is_err());
        assert_eq!(
            read(&mut conn, "target-a").unwrap()["snapshot"],
            changed_snapshot
        );

        let target_b = read(&mut conn, "target-b").unwrap();
        assert_eq!(target_b["base"], Value::Null);
        assert!(target_b["pending"].as_i64().unwrap() > 0);
        apply(
            &mut conn,
            "target-b",
            changed_revision,
            changed_snapshot.clone(),
            "next",
        )
        .unwrap();
        assert_eq!(status(&conn, "target-b").unwrap()["pending"], 0);
        assert!(
            status(&conn, "target-a").unwrap()["pending"]
                .as_i64()
                .unwrap()
                > 0
        );

        let saved = open_task_in(&mut conn, task_id).unwrap();
        assert_eq!(saved["task"]["id"], task_id);
        assert_eq!(saved["task"]["name"], "第二轮");
        // 修改任务设置不推进学习事务的版本。
        assert_eq!(saved["version"], 0);
    }

    /// 迁移旧库前创建真实文件备份，回填稳定 UID，并保留全部历史日志。
    #[test]
    fn migrates_legacy_file_with_backup_and_preserves_logs() {
        let mut path = std::env::temp_dir();
        path.push(format!(
            "beidanci-sync-migration-{}-{}.sqlite3",
            std::process::id(),
            now_ms()
        ));
        let legacy_schema = "
            CREATE TABLE tasks (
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
            CREATE TABLE app_state (
                id INTEGER PRIMARY KEY CHECK (id = 1),
                active_id INTEGER REFERENCES tasks(id) ON DELETE SET NULL
            );
            CREATE TABLE logs (
                id INTEGER PRIMARY KEY,
                task_id INTEGER NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
                at INTEGER NOT NULL,
                data TEXT NOT NULL
            );
            CREATE TABLE mastered (word_key TEXT PRIMARY KEY NOT NULL);
            INSERT INTO tasks (name, book, batch, random, spelling)
                VALUES ('旧任务', '旧词本', 20, 0, 1);
            INSERT INTO app_state (id, active_id) VALUES (1, 1);
            INSERT INTO logs (task_id, at, data)
                VALUES (1, 100, '{\"taskId\":1,\"key\":\"apple\",\"mode\":\"learn\",\"grade\":3,\"at\":100,\"complete\":true}');
            INSERT INTO mastered (word_key) VALUES ('apple');
        ";
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(legacy_schema).unwrap();
        }

        let backup_path = PathBuf::from(format!("{}.pre-sync-v1.bak", path.display()));
        {
            let conn = Connection::open(&path).unwrap();
            init(&conn).unwrap();

            let backup_count: i64 = Connection::open(&backup_path)
                .unwrap()
                .query_row("SELECT COUNT(*) FROM logs", [], |row| row.get(0))
                .unwrap();
            assert_eq!(backup_count, 1);
            let has_uid = has_column(
                &Connection::open(&backup_path)
                    .unwrap()
                    .unchecked_transaction()
                    .unwrap(),
                "tasks",
                "uid",
            )
            .unwrap();
            assert!(!has_uid);

            let (task_uid, log_uid, history_backup): (String, String, String) = conn
                .query_row(
                    "SELECT t.uid, l.uid, m.backup_path
                     FROM tasks t CROSS JOIN logs l CROSS JOIN sync_migrations m
                     WHERE t.id = 1 AND l.id = 1 AND m.version = 1",
                    [],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .unwrap();
            assert!(valid_uid(&task_uid));
            assert!(valid_uid(&log_uid));
            assert_eq!(history_backup, backup_path.to_string_lossy());

            let mut migrated = conn;
            let state = read(&mut migrated, "file-target").unwrap();
            assert_eq!(state["snapshot"]["tasks"].as_array().unwrap().len(), 1);
            assert_eq!(
                state["snapshot"]["tasks"][0]["logs"]
                    .as_array()
                    .unwrap()
                    .len(),
                1
            );
            assert_eq!(state["snapshot"]["mastered"], json!(["apple"]));
        }

        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(&backup_path);
    }
}
