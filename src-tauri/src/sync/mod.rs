mod archive;
#[cfg_attr(target_os = "android", path = "git_mobile.rs")]
mod git;
#[cfg(target_os = "android")]
pub(crate) use git::init as init_git;
mod settings;
#[cfg(test)]
mod tests;
mod transport;

use std::{collections::HashMap, sync::Mutex};

use rusqlite::{params, Connection};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tauri::State;
use uuid::Uuid;

use crate::{storage::sync as store, Database};
use archive::Head;
use git::GitRemote;
use settings::Config;

/// Git 读写固定在一次分支快照中，HTTP 服务继续使用文件版本控制。
enum Remote {
    /// WebDAV、S3 和已有 GitHub API 连接。
    Http(transport::Remote),
    /// 通用 Git 的隔离仓库。
    Git(GitRemote),
}

impl Remote {
    /// 在数据库锁外连接，Git 需先取回当前分支。
    async fn open(config: Config, secret: String) -> Result<Self, String> {
        if config.kind == "git" {
            #[cfg(target_os = "android")]
            let remote = GitRemote::open(&config.endpoint, &config.branch, &config.path, &secret);
            #[cfg(not(target_os = "android"))]
            let remote = GitRemote::open(&config.endpoint, &config.branch, &config.path);
            return remote.await.map(Self::Git);
        }
        transport::Remote::new(config, secret).map(Self::Http)
    }

    /// 读取 Git 提交快照或 HTTP 端的单个同步文件。
    async fn get(&self, key: &str) -> Result<Option<(Vec<u8>, String)>, String> {
        match self {
            Self::Http(remote) => remote.get(key).await,
            Self::Git(remote) => remote.get(key).await,
        }
    }
}

/// 只在前端需要三方合并或用户选择时保留现场。词本不经过 WebView 往返。
struct Plan {
    /// 绑定用户看到的差异，避免过期的操作应用到下一次同步。
    token: String,
    /// 同步目标隔离不同账号和目录的基线。
    target: String,
    /// 读出学习数据时的本地版本。
    revision: i64,
    /// 下载时记录的云端版本，用于条件发布。
    head: Head,
    /// Git 在提交本轮结果时继续使用同一分支快照。
    remote: Remote,
    /// 同一 GitHub 仓库可能有多个地址，确认期间切换连接要重新读取。
    config: Config,
    /// 本地原始数据，用于覆盖前备份。
    local: Value,
    /// 云端原始数据，用户确认覆盖后仍可恢复。
    cloud: Value,
    /// 合并期间按任务身份保留不可编辑的原始词本。
    books: HashMap<String, Value>,
}

/// 单个窗口只保留一次待确认的同步，提交时取走，防止重复点击。
#[derive(Default)]
pub struct Pending(Mutex<Option<Plan>>);

/// 数据库只在本地读写期间持锁，网络调用和交互确认都在锁外。
fn database(db: &Database) -> Result<std::sync::MutexGuard<'_, Connection>, String> {
    db.0.lock().map_err(|_| "无法访问本地学习数据库".into())
}

/// 恢复点保存在本机，避免把用户选择放弃的本机数据上传到云端。
fn history(conn: &Connection, target: &str) -> rusqlite::Result<Vec<Value>> {
    let mut query =
        conn.prepare("SELECT id,at FROM sync_history WHERE target=?1 ORDER BY at DESC,rowid DESC")?;
    let rows = query.query_map([target], |row| {
        Ok(json!({
            "id":row.get::<_,String>(0)?, "at":row.get::<_,i64>(1)?
        }))
    })?;
    rows.collect()
}

/// 同一份数据重试只保留一个恢复点，每个同步目标保留最近六份。
fn backup(conn: &Connection, target: &str, snapshot: &Value) -> Result<(), String> {
    let raw = serde_json::to_vec(snapshot).map_err(|e| e.to_string())?;
    let bytes = archive::compress(&raw)?;
    let id = format!("{:x}", Sha256::digest(&raw));
    let at = time::OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000;
    conn.execute(
        "INSERT OR REPLACE INTO sync_history(target,id,at,data) VALUES (?1,?2,?3,?4)",
        params![target, id, at as i64, bytes],
    )
    .map_err(|e| e.to_string())?;
    trim_history(conn, target).map_err(|e| e.to_string())?;
    Ok(())
}

/// 创建恢复点或沿用旧连接的历史后都只保留最近六份。
fn trim_history(conn: &Connection, target: &str) -> rusqlite::Result<()> {
    conn.execute("DELETE FROM sync_history WHERE rowid IN
        (SELECT rowid FROM sync_history WHERE target=?1 ORDER BY at DESC,rowid DESC LIMIT -1 OFFSET 6)",
        [target])?;
    Ok(())
}

/// 设置页只接收应用凭据是否存在，桌面 Git 连接自行通过系统认证。
#[tauri::command]
pub async fn sync_status(db: State<'_, Database>) -> Result<Value, String> {
    let conn = database(&db)?;
    let saved = settings::load(&conn)?;
    let configured = saved.is_some();
    let config = saved.unwrap_or_default();
    let mut result = json!({"config":config, "configured":configured, "hasSecret":false,
        "pending":0, "lastSync":null, "history":[]});
    if configured {
        result["hasSecret"] =
            Value::Bool(settings::needs_secret(&config) && settings::resolve(&conn, &config, "").is_ok());
        let target = config.target();
        let state = store::status(&conn, &target)?;
        result["pending"] = state["pending"].clone();
        result["lastSync"] = state["lastSync"].clone();
        result["history"] = Value::Array(history(&conn, &target).map_err(|e| e.to_string())?);
    }
    Ok(result)
}

/// 保存前检查目标是否可连接，Git 的写入权限由首次实际推送确认。
#[tauri::command]
pub async fn sync_configure(
    db: State<'_, Database>,
    config: Config,
    secret: String,
    save: bool,
) -> Result<(), String> {
    let config = settings::validate(&config)?;
    if config.kind == "github" {
        return Err("请用仓库克隆地址配置 Git 同步。".into());
    }
    let resolved = settings::resolve(&*database(&db)?, &config, &secret)?;
    if let Remote::Http(remote) = Remote::open(config.clone(), resolved).await? {
        remote.test().await?;
    }
    if save {
        settings::save(&mut *database(&db)?, &config, &secret)?;
    }
    Ok(())
}

/// 断开仅移除当前应用的连接信息与凭据。
#[tauri::command]
pub async fn sync_disconnect(db: State<'_, Database>) -> Result<(), String> {
    settings::disconnect(&mut *database(&db)?)
}

/// 读取目标和所需的应用凭据，网络请求在释放数据库锁后开始。
fn connection_settings(conn: &Connection) -> Result<(Config, String), String> {
    let config = settings::load(conn)?.ok_or("请先配置同步服务")?;
    let secret = settings::resolve(conn, &config, "")?;
    Ok((config, secret))
}

/// 将大词本留在后端。同一任务不能在两台设备绑定不同的词本。
fn detach(snapshot: &Value, books: &mut HashMap<String, Value>) -> Result<Value, String> {
    if snapshot.is_null() {
        return Ok(Value::Null);
    }
    let mut result = snapshot.clone();
    for task in result["tasks"].as_array_mut().ok_or("同步数据缺少任务")? {
        let uid = task["uid"].as_str().ok_or("任务缺少同步标识")?.to_owned();
        let words = task["words"].take();
        if *books.entry(uid).or_insert_with(|| words.clone()) != words {
            return Err("同一任务的词本内容不一致，已停止同步".into());
        }
        task["words"] = json!([]);
    }
    Ok(result)
}

/// 先取得清单再读取本地数据。用户看到差异后提交时，双方版本都必须仍然有效。
#[tauri::command]
pub async fn sync_prepare(
    db: State<'_, Database>,
    pending: State<'_, Pending>,
    restore: Option<String>,
) -> Result<Value, String> {
    let (config, secret) = connection_settings(&*database(&db)?)?;
    let target = config.target();
    let remote = Remote::open(config.clone(), secret).await?;
    let head = Head::read(&remote).await?;
    if restore.is_none() {
        if let Some(id) = head.fingerprint()? {
            if store::confirm_unchanged(&*database(&db)?, &target, &id)? {
                return Ok(json!({"changed": false}));
            }
        }
    }
    let mut state = store::read(&mut *database(&db)?, &target)?;
    let local = state["snapshot"].take();
    let base = state["base"].take();
    let revision = state["revision"].as_i64().ok_or("读取同步版本失败")?;
    let cloud = head.download(&remote, &base).await?;
    if !cloud.is_null() {
        store::validate(&cloud)?;
    }
    let mut plan = Plan {
        token: Uuid::new_v4().to_string(),
        target,
        revision,
        head,
        remote,
        config,
        local,
        cloud,
        books: HashMap::new(),
    };
    // 单边变化和无变化是日常路径，直接使用后端快照，避免向页面传输全部答题记录。
    if restore.is_none() {
        let empty = json!({"tasks":[], "active":null,"mastered":[]});
        let local_only = plan.cloud == base
            || plan.cloud == plan.local
            || (base.is_null() && plan.cloud == empty);
        let cloud_only = plan.local == base || (base.is_null() && plan.local == empty);
        if local_only || cloud_only {
            let snapshot = if local_only { &plan.local } else { &plan.cloud };
            let changed = commit(&db, &plan, snapshot.clone()).await?;
            return Ok(json!({"changed":changed}));
        }
    }
    if let Some(id) = restore {
        let bytes: Vec<u8> = database(&db)?
            .query_row(
                "SELECT data FROM sync_history WHERE target=?1 AND id=?2",
                params![plan.target, id],
                |row| row.get(0),
            )
            .map_err(|_| "恢复点已失效，请重新选择")?;
        let snapshot = archive::restore(&bytes)?;
        return Ok(json!({"changed":commit(&db,&plan,snapshot).await?}));
    }
    let response = json!({"token":plan.token,"local":detach(&plan.local,&mut plan.books)?, "base":detach(&base,&mut plan.books)?,
        "remote":detach(&plan.cloud,&mut plan.books)?});
    *pending.0.lock().map_err(|_| "同步状态不可用")? = Some(plan);
    Ok(response)
}

/// 取消首次同步或冲突对话框时立即释放暂存词本。
#[tauri::command]
pub fn sync_cancel(pending: State<'_, Pending>) -> Result<(), String> {
    pending.0.lock().map_err(|_| "同步状态不可用")?.take();
    Ok(())
}

/// 在发布前验证合并结果并备份有差异的一侧。条件写入失败时保留本地待同步变化。
#[tauri::command]
pub async fn sync_finish(
    db: State<'_, Database>,
    pending: State<'_, Pending>,
    token: String,
    mut snapshot: Value,
) -> Result<bool, String> {
    let mut plan = pending
        .0
        .lock()
        .map_err(|_| "同步状态不可用")?
        .take()
        .filter(|p| p.token == token)
        .ok_or("本次同步已过期，请重试")?;
    for task in snapshot
        .get_mut("tasks")
        .and_then(Value::as_array_mut)
        .ok_or("缺少任务")?
    {
        let uid = task["uid"].as_str().ok_or("缺少任务标识")?;
        let words = plan.books.remove(uid).ok_or("任务词本已失效")?;
        task["words"] = words;
    }
    commit(&db, &plan, snapshot).await
}

/// 单边同步与人工处理冲突共用同一提交顺序，远端写入成功后才推进本地基线。
async fn commit(db: &Database, plan: &Plan, snapshot: Value) -> Result<bool, String> {
    store::validate(&snapshot)?;
    let local_change = snapshot != plan.local;
    let remote_change = snapshot != plan.cloud;
    let (config, secret) = {
        let conn = database(db)?;
        let (config, secret) = connection_settings(&conn)?;
        let target = config.target();
        if target != plan.target
            || config.kind != plan.config.kind
            || config.endpoint != plan.config.endpoint
        {
            return Err("同步服务已切换，请重试".into());
        }
        store::check_revision(&conn, plan.revision)?;
        if local_change {
            backup(&conn, &target, &plan.local)?;
        }
        if remote_change && !plan.cloud.is_null() {
            backup(&conn, &target, &plan.cloud)?;
        }
        (config, secret)
    };
    let fingerprint = if remote_change {
        if let Remote::Git(_) = &plan.remote {
            plan.head.publish(&plan.remote, snapshot.clone()).await?
        } else {
            let remote = Remote::open(config, secret).await?;
            plan.head.publish(&remote, snapshot.clone()).await?
        }
    } else {
        plan.head.fingerprint()?.ok_or("缺少云端清单")?
    };
    store::apply(
        &mut *database(db)?,
        &plan.target,
        plan.revision,
        snapshot,
        &fingerprint,
    )?;
    Ok(local_change)
}
