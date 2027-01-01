use crate::platform::credentials;
use reqwest::Url;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

/// 默认远端目录前缀，三种服务共用同一约定。
const DEFAULT_PATH: &str = "beidanci";

/// SQLite 故障统一返回中文摘要，避免暴露底层细节。
const DATABASE_ERROR: &str = "无法读写同步设置数据库。";

/// S3 默认客户端标识；部分服务按创建密钥时选择的客户端校验请求头，用户可在设置中修改。
const DEFAULT_S3_USER_AGENT: &str = "rclone/v1.6";

/// 缺少客户端标识字段时回退到默认值；显式保存的空字符串仍表示不主动发送。
fn default_s3_user_agent() -> String {
    DEFAULT_S3_USER_AGENT.to_owned()
}

/// 单个同步目标的配置，密钥不包含在此结构中。
#[derive(Clone, Serialize, Deserialize)]
pub struct Config {
    /// 同步服务类型。github 仅供既有连接继续同步。
    pub kind: String,
    /// WebDAV 或 S3 的服务地址，或者 Git 仓库的克隆地址。
    pub endpoint: String,
    /// WebDAV 账号或 S3 Access Key ID。
    pub username: String,
    /// S3 存储桶所在区域。
    pub region: String,
    /// S3 存储桶名称。
    pub bucket: String,
    /// S3 客户端标识；部分服务按创建密钥时绑定的客户端检查此请求头，留空不主动发送。
    /// 前端使用 camelCase，需显式重命名，否则输入值会在反序列化时静默丢失。
    #[serde(default = "default_s3_user_agent", rename = "userAgent")]
    pub user_agent: String,
    /// GitHub 仓库，格式为 owner/repo。
    pub repo: String,
    /// Git 同步分支。
    pub branch: String,
    /// 远端保存同步数据的目录或路径前缀。
    pub path: String,
    /// 应用启动时自动同步。
    pub startup: bool,
    /// 退出应用前同步。
    pub exit: bool,
    /// 收起到托盘时同步。
    pub hide: bool,
    /// 从托盘恢复时同步。
    pub show: bool,
}

impl Default for Config {
    /// 未配置时提供统一目录和默认开启的同步时机开关。
    fn default() -> Self {
        Self {
            kind: "webdav".into(),
            endpoint: String::new(),
            username: String::new(),
            region: "us-east-1".into(),
            bucket: String::new(),
            user_agent: DEFAULT_S3_USER_AGENT.into(),
            repo: String::new(),
            branch: "main".into(),
            path: DEFAULT_PATH.into(),
            startup: true,
            exit: true,
            hide: true,
            show: true,
        }
    }
}

impl Config {
    /// 凭据和同步基线只绑定规范化后的服务、账号和目录，开关变化仍沿用原目标。
    pub fn target(&self) -> String {
        if let Some(repo) = self.github_repository() {
            // 同一 GitHub 仓库的标准 HTTPS 和 SSH 地址共享原协议的基线与恢复点。
            return self.target_hash("github", "", &repo.to_ascii_lowercase());
        }
        self.target_hash(&self.kind, &self.endpoint, &self.repo)
    }

    /// 从官方克隆地址识别可沿用旧基线的 GitHub 仓库。
    fn github_repository(&self) -> Option<String> {
        if self.kind != "git" {
            return None;
        }
        let parsed = parse_git_endpoint(&self.endpoint).ok()?;
        let official = match (
            parsed.scheme(),
            parsed.host_str(),
            parsed.port(),
            parsed.username(),
        ) {
            ("https", Some("github.com"), None, "") => true,
            ("ssh", Some(host), None | Some(22), "git")
                if host.eq_ignore_ascii_case("github.com") =>
            {
                true
            }
            ("ssh", Some(host), Some(443), "git")
                if host.eq_ignore_ascii_case("ssh.github.com") =>
            {
                true
            }
            _ => false,
        };
        if !official {
            return None;
        }
        let path = parsed.path().trim_matches('/');
        validate_repo(path.strip_suffix(".git").unwrap_or(path)).ok()
    }

    /// 保留既有字段和长度编码，历史配置继续使用原有目标标识。
    fn target_hash(&self, kind: &str, endpoint: &str, repo: &str) -> String {
        let mut identity = Sha256::new();
        for field in [
            kind,
            endpoint,
            &self.username,
            &self.region,
            &self.bucket,
            repo,
            &self.branch,
            &self.path,
        ] {
            identity.update((field.len() as u64).to_be_bytes());
            identity.update(field.as_bytes());
        }
        format!("{:x}", identity.finalize())
    }
}

/// 校验并格式化配置，仅在当前服务所需的字段上正常工作。
pub fn validate(config: &Config) -> Result<Config, String> {
    let kind = config.kind.as_str();
    if !matches!(kind, "webdav" | "s3" | "git" | "github") {
        return Err("请选择有效的同步服务类型。".into());
    }
    let mut result = Config {
        kind: kind.into(),
        endpoint: String::new(),
        username: String::new(),
        region: String::new(),
        bucket: String::new(),
        user_agent: String::new(),
        repo: String::new(),
        branch: String::new(),
        path: validate_path(config.path.trim().trim_matches('/'))?,
        startup: config.startup,
        exit: config.exit,
        hide: config.hide,
        show: config.show,
    };
    match kind {
        "webdav" => {
            let endpoint = normalize_service_url(&config.endpoint)?;
            result.endpoint = endpoint;
            result.username = required(&config.username, "请填写 WebDAV 用户名。")?;
        }
        "s3" => {
            result.endpoint = normalize_service_url(&config.endpoint)?;
            result.username = required(&config.username, "请填写 S3 Access Key ID。")?;
            result.region = required(&config.region, "请填写 S3 区域。")?;
            result.bucket = validate_bucket(&config.bucket)?;
            result.user_agent = validate_user_agent(&config.user_agent)?;
        }
        "git" => {
            result.endpoint = git_endpoint(&config.endpoint)?;
            result.branch = validate_branch(&config.branch)?;
            if result
                .path
                .split('/')
                .any(|part| part.eq_ignore_ascii_case(".git"))
            {
                return Err("同步目录不能包含 .git。".into());
            }
        }
        "github" => {
            if !config.endpoint.is_empty() {
                return Err("GitHub 同步仅支持 github.com 私有仓库。".into());
            }
            result.repo = validate_repo(&config.repo)?;
            result.branch = validate_branch(&config.branch)?;
        }
        _ => unreachable!("服务类型已经校验"),
    }
    Ok(result)
}

/// 只接受 Git 的 HTTPS 或 SSH 克隆地址。SCP 格式的路径可能相对用户主目录，保留原语义。
pub(super) fn git_endpoint(value: &str) -> Result<String, String> {
    let value = value.trim();
    let parsed = parse_git_endpoint(value)?;
    if value.contains("://") {
        return Ok(parsed.as_str().trim_end_matches('/').to_owned());
    }
    Ok(value.trim_end_matches('/').to_owned())
}

/// 统一检查主机、协议和用户信息，拒绝本地路径、访问令牌和外部 Git 助手地址。
pub(super) fn parse_git_endpoint(value: &str) -> Result<Url, String> {
    let invalid =
        || "请输入不含密钥的 Git HTTPS 或 SSH 克隆地址。".to_string();
    if value
        .chars()
        .any(|ch| ch.is_control() || ch.is_whitespace() || ch == '\\')
    {
        return Err(invalid());
    }
    let parsed = if value.contains("://") {
        Url::parse(value)
    } else {
        let (user, location) = value.split_once('@').ok_or_else(invalid)?;
        let (host, path) = if location.starts_with('[') {
            let (host, path) = location.split_once("]:").ok_or_else(invalid)?;
            (&location[..host.len() + 1], path)
        } else {
            location.split_once(':').ok_or_else(invalid)?
        };
        if user.is_empty() || host.contains('@') || path.trim_matches('/').is_empty() {
            return Err(invalid());
        }
        Url::parse(&format!(
            "ssh://{user}@{host}/{}",
            path.trim_start_matches('/')
        ))
    }
    .map_err(|_| invalid())?;
    if parsed.host().is_none()
        || parsed.path().trim_matches('/').is_empty()
        || parsed.password().is_some()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
    {
        return Err(invalid());
    }
    match parsed.scheme() {
        "https" if parsed.username().is_empty() => Ok(parsed),
        "ssh"
            if !parsed.username().starts_with('-')
                && parsed.username().bytes().all(|byte| {
                    byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.')
                }) =>
        {
            Ok(parsed)
        }
        _ => Err(invalid()),
    }
}

/// HTTP 地址仅接受无凭据、查询参数和片段的绝对地址。
fn normalize_service_url(value: &str) -> Result<String, String> {
    let mut url = Url::parse(value).map_err(|_| "请输入有效的 HTTP 或 HTTPS 服务地址。")?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err("请输入不含账号、查询参数或片段的 HTTP 或 HTTPS 服务地址。".into());
    }
    let path = url.path().trim_end_matches('/').to_owned();
    url.set_path(if path.is_empty() { "/" } else { &path });
    Ok(url.as_str().into())
}

/// 合并冗余分隔符，拒绝相对路径和控制字符。
fn validate_path(value: &str) -> Result<String, String> {
    let segments: Vec<_> = value
        .split('/')
        .filter(|segment| !segment.is_empty())
        .collect();
    if segments.is_empty() {
        return Err("请填写有效的同步目录。".into());
    }
    for &segment in &segments {
        if segment == "." || segment == ".." {
            return Err("同步目录不能包含相对路径。".into());
        }
        if !segment
            .chars()
            .all(|character| !character.is_control() && character != '\\')
        {
            return Err("同步目录包含不支持的字符。".into());
        }
    }
    Ok(segments.join("/"))
}

/// 去除首尾空白并要求非空，错误信息不回显用户输入。
fn required(value: &str, message: &str) -> Result<String, String> {
    let value = value.trim();
    if value.is_empty() {
        return Err(message.into());
    }
    Ok(value.to_owned())
}

/// S3 桶名遵守通用 DNS 兼容命名规则。
fn validate_bucket(value: &str) -> Result<String, String> {
    let valid = (3..=63).contains(&value.len())
        && value.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-' || byte == b'.'
        })
        && value
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphanumeric)
        && value
            .as_bytes()
            .last()
            .is_some_and(u8::is_ascii_alphanumeric)
        && !value.contains("..")
        && !value.contains(".-")
        && !value.contains("-.");
    if !valid {
        return Err("S3 存储桶名称格式不正确。".into());
    }
    Ok(value.to_owned())
}

/// 客户端标识可留空；填写时只允许可见 ASCII 和空格，避免请求头注入及签名换行歧义。
fn validate_user_agent(value: &str) -> Result<String, String> {
    let value = value.trim();
    if value.len() > 512
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_graphic() || byte == b' ')
    {
        return Err("S3 User-Agent 格式无效。".into());
    }
    Ok(value.to_owned())
}

/// 仓库必须为 owner/repo 两段，拒绝额外斜杠。
fn validate_repo(value: &str) -> Result<String, String> {
    let mut parts = value.split('/');
    let owner = parts.next().unwrap_or_default();
    let repo = parts.next().unwrap_or_default();
    if parts.next().is_some() || !valid_repo_part(owner, 39) || !valid_repo_part(repo, 100) {
        return Err("GitHub 仓库须使用 owner/repo 格式。".into());
    }
    Ok(value.to_owned())
}

/// 仓库两段只接受 GitHub 允许的标识字符。
fn valid_repo_part(value: &str, max: usize) -> bool {
    (1..=max).contains(&value.len())
        && value.bytes().all(|byte| {
            byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_' || byte == b'.'
        })
        && !value.starts_with('.')
        && !value.ends_with('.')
}

/// 分支名禁止空白、控制字符和 Git 的保留形式。
fn validate_branch(value: &str) -> Result<String, String> {
    let invalid = value.is_empty()
        || value == "@"
        || value.len() > 255
        || value.starts_with('-')
        || value.ends_with('.')
        || value.ends_with('/')
        || value.contains("..")
        || value.contains("@{")
        || value.contains("//")
        || value.contains("\\")
        || value.chars().any(|character| {
            character.is_control()
                || character.is_whitespace()
                || matches!(
                    character,
                    '~' | '^' | ':' | '?' | '*' | '[' | ']' | '\0' | '\u{7f}'
                )
        })
        || value.split('/').any(|part| {
            part.is_empty()
                || part.starts_with('.')
                || part.ends_with('.')
                || part.ends_with(".lock")
        });
    if invalid {
        return Err("Git 分支名格式不正确。".into());
    }
    Ok(value.to_owned())
}

/// 仅持久化公开配置与凭据引用，连接时根据配置重新校验目标摘要。
const SCHEMA: &str = "CREATE TABLE IF NOT EXISTS sync_settings (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    config TEXT NOT NULL,
    target TEXT NOT NULL,
    slot TEXT NOT NULL
)";

/// 初次打开时按需建表，历史配置同样经过入口校验。
pub fn load(conn: &Connection) -> Result<Option<Config>, String> {
    conn.execute_batch(SCHEMA).map_err(|_| DATABASE_ERROR)?;
    let saved: Option<String> = conn
        .query_row("SELECT config FROM sync_settings WHERE id=1", [], |row| {
            row.get(0)
        })
        .optional()
        .map_err(|_| DATABASE_ERROR)?;
    saved
        .map(|raw| validate(&serde_json::from_str(&raw).map_err(|_| "同步配置已损坏")?))
        .transpose()
}

/// 凭据引用由数据库记录，切换目标时必须同目标摘要一起更新。
fn reference(conn: &Connection) -> Result<Option<(String, String)>, String> {
    conn.execute_batch(SCHEMA).map_err(|_| DATABASE_ERROR)?;
    conn.query_row(
        "SELECT target,slot FROM sync_settings WHERE id=1",
        [],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )
    .optional()
    .map_err(|_| DATABASE_ERROR.into())
}

/// 桌面 Git 使用已有系统凭据，Android 由应用为此仓库单独保存授权。
pub(super) fn needs_secret(config: &Config) -> bool {
    cfg!(target_os = "android") || config.kind != "git"
}

/// Linux 刷新状态时只查保存记录，避免密钥环锁定时反复要求解锁或误报密钥丢失。
pub(super) fn has_secret(conn: &Connection, config: &Config) -> Result<bool, String> {
    if !needs_secret(config) {
        return Ok(false);
    }
    #[cfg(target_os = "linux")]
    return Ok(reference(conn)?
        .is_some_and(|(target, slot)| target == config.target() && !slot.is_empty()));
    #[cfg(not(target_os = "linux"))]
    Ok(resolve(conn, config, "").is_ok())
}

/// 仅对同一规范化目标复用密钥。WebDAV 密码可含空格和非 ASCII 字符。
pub fn resolve(conn: &Connection, config: &Config, secret: &str) -> Result<String, String> {
    if !needs_secret(config) {
        if !secret.is_empty() {
            return Err("Git 同步使用系统 Git 凭据，请在系统 Git 中配置密钥。".into());
        }
        return Ok(String::new());
    }
    if !secret.is_empty() {
        if secret.chars().any(char::is_control) {
            return Err("同步密钥包含无效字符。".into());
        }
        return Ok(secret.to_owned());
    }
    // GitHub 的 HTTPS 和 SSH 地址可共用学习基线，登录凭据只能用于原克隆地址。
    #[cfg(target_os = "android")]
    if config.kind == "git"
        && !load(conn)?.is_some_and(|saved| saved.kind == "git" && saved.endpoint == config.endpoint)
    {
        return Err("当前 Git 地址没有已保存的凭据，请重新输入。".into());
    }
    let (target, slot) = reference(conn)?
        .filter(|(target, _)| target == &config.target())
        .ok_or("当前同步目标没有已保存的密钥，请重新输入。")?;
    credentials::sync_read(&format!("{target}-{slot}"))
}

/// 先写新密钥，再原子更新引用。任一步失败都可以继续使用上一次的配置。
pub fn save(conn: &mut Connection, config: &Config, secret: &str) -> Result<(), String> {
    let previous = reference(conn)?;
    let target = config.target();
    let raw = serde_json::to_string(config).map_err(|_| DATABASE_ERROR)?;
    if !needs_secret(config) {
        return save_git(conn, config, &target, &raw, previous);
    }
    // 仅修改同步时机时保留原凭据，目标变化必须重新输入密钥。
    if secret.is_empty() {
        let changed = conn
            .execute(
                "UPDATE sync_settings SET config=?1 WHERE target=?2",
                params![raw, target],
            )
            .map_err(|_| DATABASE_ERROR)?;
        return if changed == 1 {
            Ok(())
        } else {
            Err("请重新输入当前目标的同步密钥。".into())
        };
    }
    let slot = Uuid::new_v4().to_string();
    let account = format!("{target}-{slot}");
    credentials::sync_write(&account, secret)?;
    if conn
        .execute(
            "INSERT OR REPLACE INTO sync_settings(id,config,target,slot) VALUES(1,?1,?2,?3)",
            params![raw, target, slot],
        )
        .is_err()
    {
        let _ = credentials::sync_delete(&account);
        return Err(DATABASE_ERROR.into());
    }
    if let Some((old_target, old_slot)) = previous.filter(|(_, slot)| !slot.is_empty()) {
        let _ = credentials::sync_delete(&format!("{old_target}-{old_slot}"));
    }
    Ok(())
}

/// 用空槽位表示 Git 由系统负责认证。旧 GitHub 的大小写写法需迁移到同一目标下。
fn save_git(
    conn: &mut Connection,
    config: &Config,
    target: &str,
    raw: &str,
    previous: Option<(String, String)>,
) -> Result<(), String> {
    let tx = conn.transaction().map_err(|_| DATABASE_ERROR)?;
    if let Some(repo) = config.github_repository() {
        // 即使已断开旧连接，仍可用原大小写的克隆地址找到旧目标。
        let old = load(&tx)?.filter(|old| {
            old.kind == "github"
                && old.branch == config.branch
                && old.path == config.path
                && repo.eq_ignore_ascii_case(&old.repo)
        });
        let previous_target = if let Some(old) = old {
            old.target()
        } else {
            config.target_hash("github", "", &repo)
        };
        copy_github_history(&tx, target, &previous_target)?;
    }
    tx.execute(
        "INSERT OR REPLACE INTO sync_settings(id,config,target,slot) VALUES(1,?1,?2,'')",
        params![raw, target],
    )
    .map_err(|_| DATABASE_ERROR)?;
    tx.commit().map_err(|_| DATABASE_ERROR)?;
    if let Some((old_target, old_slot)) = previous.filter(|(_, slot)| !slot.is_empty()) {
        let _ = credentials::sync_delete(&format!("{old_target}-{old_slot}"));
    }
    Ok(())
}

/// 同一仓库多个大小写写法曾独立同步时，合并恢复点并保留最近成功的基线。
fn copy_github_history(conn: &Connection, target: &str, previous: &str) -> Result<(), String> {
    if target == previous {
        return Ok(());
    }
    conn.execute(
        "INSERT INTO sync_targets (target,base,manifest,synced_revision,last_sync)
         SELECT ?1,base,manifest,synced_revision,last_sync FROM sync_targets WHERE target=?2
         ON CONFLICT(target) DO UPDATE SET base=excluded.base, manifest=excluded.manifest,
            synced_revision=excluded.synced_revision, last_sync=excluded.last_sync
         WHERE COALESCE(excluded.last_sync,0)>=COALESCE(sync_targets.last_sync,0)",
        params![target, previous],
    )
    .map_err(|_| DATABASE_ERROR)?;
    conn.execute(
        "INSERT INTO sync_history (target,id,at,data)
         SELECT ?1,id,at,data FROM sync_history WHERE target=?2
         ON CONFLICT(target,id) DO UPDATE SET at=MAX(sync_history.at,excluded.at)",
        params![target, previous],
    )
    .map_err(|_| DATABASE_ERROR)?;
    super::trim_history(conn, target).map_err(|_| DATABASE_ERROR)?;
    Ok(())
}

/// 断开时只移除当前目标的授权，云端文件由用户管理。
pub fn disconnect(conn: &mut Connection) -> Result<(), String> {
    let tx = conn.transaction().map_err(|_| DATABASE_ERROR)?;
    if let Some((target, slot)) = reference(&tx)? {
        if let Some(old) = load(&tx)?.filter(|old| old.kind == "github") {
            let canonical = old.target_hash("github", "", &old.repo.to_ascii_lowercase());
            copy_github_history(&tx, &canonical, &target)?;
        }
        // 先验证设置行可删除，凭据管理器拒绝操作时自动回滚配置。
        tx.execute("DELETE FROM sync_settings WHERE id=1", [])
            .map_err(|_| DATABASE_ERROR)?;
        if !slot.is_empty() {
            credentials::sync_delete(&format!("{target}-{slot}"))?;
        }
    }
    tx.commit().map_err(|_| DATABASE_ERROR.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 状态刷新无需打开密钥环，只有同一目标且有槽位才显示已保存。
    #[cfg(target_os = "linux")]
    #[test]
    fn saved_secret_status_uses_the_matching_slot() {
        let conn = Connection::open_in_memory().unwrap();
        let mut config = Config::default();
        assert!(!has_secret(&conn, &config).unwrap());
        conn.execute(
            "INSERT INTO sync_settings(id,config,target,slot) VALUES(1,'{}',?1,'slot')",
            [config.target()],
        )
        .unwrap();
        assert!(has_secret(&conn, &config).unwrap());
        config.path.push_str("/other");
        assert!(!has_secret(&conn, &config).unwrap());
        conn.execute("UPDATE sync_settings SET slot=''", [])
            .unwrap();
        assert!(!has_secret(&conn, &Config::default()).unwrap());
    }

    /// 仅手动运行，使用随机目标验证真实 Windows 凭据生命周期。
    #[cfg(target_os = "windows")]
    #[test]
    #[ignore = "需要访问本机 Windows 凭据管理器"]
    fn temporary_windows_credential() {
        let mut conn = Connection::open_in_memory().unwrap();
        let config = validate(&Config {
            username: Uuid::new_v4().to_string(),
            endpoint: "https://sync-check.invalid".into(),
            ..Default::default()
        })
        .unwrap();
        save(&mut conn, &config, "dummy fixture").unwrap();
        let read = resolve(&conn, &config, "");
        let different = resolve(
            &conn,
            &Config {
                path: "second".into(),
                ..config
            },
            "",
        );
        disconnect(&mut conn).unwrap();
        assert_eq!(read.unwrap(), "dummy fixture");
        assert!(different.is_err());
        assert!(load(&conn).unwrap().is_none());
    }

    /// 切换时机不改变远端身份，换目录、账号或主机则不能沿用原凭据。
    #[test]
    fn credential_scope_is_the_normalized_target() {
        let conn = Connection::open_in_memory().unwrap();
        let mut config = Config {
            endpoint: "https://EXAMPLE.com/dav/".into(),
            username: "user".into(),
            ..Default::default()
        };
        let original = validate(&config).unwrap();
        config.exit = false;
        config.endpoint = "https://example.com/dav".into();
        assert_eq!(original.target(), validate(&config).unwrap().target());
        config.path = "other".into();
        assert_ne!(original.target(), validate(&config).unwrap().target());
        assert!(resolve(&conn, &config, "").is_err());
        assert!(load(&conn).unwrap().is_none());
        assert_eq!(resolve(&conn, &original, "测 试").unwrap(), "测 试");
        config.endpoint = "https://user@example.com/dav".into();
        assert!(validate(&config).is_err());
    }

    /// 请求头调整不更换同步目标；旧配置缺字段取默认值，显式空值和自定义值原样保留。
    #[test]
    fn s3_user_agent_defaults_and_is_not_part_of_target() {
        let mut config = Config {
            kind: "s3".into(),
            endpoint: "https://s3.example.com".into(),
            username: "access".into(),
            region: "us-east-1".into(),
            bucket: "bucket".into(),
            ..Default::default()
        };
        let original = validate(&config).unwrap();
        let legacy: Config =
            serde_json::from_str(r#"{"kind":"s3","endpoint":"https://s3.example.com","username":"access","region":"us-east-1","bucket":"bucket","repo":"","branch":"main","path":"beidanci","startup":true,"exit":true,"hide":true,"show":true}"#)
                .unwrap();
        assert_eq!(legacy.user_agent, "rclone/v1.6");
        assert_eq!(validate(&legacy).unwrap().target(), original.target());
        // 已显式保存的空值代表不主动发送，不能被默认值覆盖。
        let empty: Config = serde_json::from_str(&serde_json::to_string(&Config {
            user_agent: String::new(),
            ..config.clone()
        }).unwrap()).unwrap();
        assert_eq!(empty.user_agent, "");
        config.user_agent = "  rclone/v1.68.0  ".into();
        let selected = validate(&config).unwrap();
        assert_eq!(selected.user_agent, "rclone/v1.68.0");
        assert_eq!(selected.target(), original.target());
        // 保存到数据库和回传前端都使用 userAgent，两端字段名必须一致。
        let json = serde_json::to_string(&selected).unwrap();
        assert!(json.contains("\"userAgent\":\"rclone/v1.68.0\""), "{json}");
        assert!(!json.contains("user_agent"));
        let restored: Config = serde_json::from_str(&json).unwrap();
        assert_eq!(restored.user_agent, "rclone/v1.68.0");
        for invalid in ["bad\r\nheader", "客户端", "a\tb", &"x".repeat(513)] {
            config.user_agent = invalid.into();
            assert!(validate(&config).is_err(), "{invalid:?}");
        }
    }

    /// GitHub 使用令牌和仓库定位，不要求额外的账号字段。
    #[test]
    fn github_requires_a_repo_and_safe_branch() {
        let mut cfg = Config {
            kind: "github".into(),
            repo: "owner/private".into(),
            ..Default::default()
        };
        assert!(validate(&cfg).is_ok());
        cfg.endpoint = "https://other.example.com".into();
        assert!(validate(&cfg).is_err());
        cfg.endpoint.clear();
        cfg.branch = "../other".into();
        assert!(validate(&cfg).is_err());
        cfg.branch = "main".into();
        cfg.path = "../other".into();
        assert!(validate(&cfg).is_err());
    }

    /// 不同服务可使用同一表单，系统凭据的使用不改变 URL 和分支的安全约束。
    #[test]
    fn accepts_git_clone_addresses_without_embedded_secrets() {
        let mut config = Config {
            kind: "git".into(),
            branch: "study/sync".into(),
            ..Default::default()
        };
        for address in [
            "https://gitee.com/owner/vocabulary.git",
            "https://git.example.org/team/nested/vocabulary.git",
            "ssh://git@git.example.org:2222/team/vocabulary.git",
            "git@git.example.org:team/vocabulary.git",
        ] {
            config.endpoint = address.into();
            let saved = validate(&config).unwrap();
            assert_eq!(saved.endpoint, address);
            assert_eq!(saved.branch, "study/sync");
        }
        for address in [
            "file:///tmp/vocabulary.git",
            "http://git.example.org/team/vocabulary.git",
            "https://token@git.example.org/team/vocabulary.git",
            "https://git.example.org/team/vocabulary.git?token=abc",
            "ssh://git:token@git.example.org/team/vocabulary.git",
            "ext::some-helper",
            "D:/local/repo.git",
        ] {
            config.endpoint = address.into();
            assert!(validate(&config).is_err(), "{address}");
        }
    }

    /// 旧版的大小写地址在成功切换后沿用基线、最近同步时间和恢复点。
    #[test]
    fn git_keeps_matching_github_history_and_base() {
        let mut conn = Connection::open_in_memory().unwrap();
        crate::storage::init(&conn).unwrap();
        let old = validate(&Config {
            kind: "github".into(),
            repo: "Owner/Study".into(),
            path: "study/sync".into(),
            ..Default::default()
        })
        .unwrap();
        let git = Config {
            kind: "git".into(),
            endpoint: "git@github.com:owner/study.git".into(),
            ..old.clone()
        };
        let new = validate(&git).unwrap();
        let old_target = old.target();
        let new_target = new.target();
        assert_ne!(old_target, new_target);
        let https = validate(&Config {
            endpoint: "https://github.com/Owner/Study.git".into(),
            ..git.clone()
        })
        .unwrap();
        assert_eq!(https.target(), new_target);
        let wrong_host = validate(&Config {
            endpoint: "https://gitee.com/Owner/Study.git".into(),
            ..git
        })
        .unwrap();
        assert_ne!(wrong_host.target(), new_target);
        let old_json = serde_json::to_string(&old).unwrap();
        conn.execute_batch(SCHEMA).unwrap();
        conn.execute(
            "INSERT INTO sync_settings VALUES (1,?1,?2,'')",
            params![old_json, old_target],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO sync_targets VALUES (?1,'{}','manifest',0,17)",
            [&old_target],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO sync_targets VALUES (?1,'{}','stale',0,10)",
            [&new_target],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO sync_history VALUES (?1,'backup',99,X'0001')",
            [&old_target],
        )
        .unwrap();

        assert!(resolve(&conn, &new, "secret").is_err());
        disconnect(&mut conn).unwrap();
        assert!(load(&conn).unwrap().is_none());
        save(&mut conn, &new, "").unwrap();
        let saved = load(&conn).unwrap().unwrap();
        assert_eq!(saved.kind, "git");
        assert_eq!(resolve(&conn, &saved, "").unwrap(), "");
        assert_eq!(
            reference(&conn).unwrap(),
            Some((new_target.clone(), "".into()))
        );
        let (base, manifest, last_sync): (String, String, i64) = conn
            .query_row(
                "SELECT base,manifest,last_sync FROM sync_targets WHERE target=?1",
                [&new_target],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(
            (base, manifest, last_sync),
            ("{}".into(), "manifest".into(), 17)
        );
        assert_eq!(
            super::super::history(&conn, &new_target).unwrap()[0]["id"],
            "backup"
        );
        disconnect(&mut conn).unwrap();
        assert!(load(&conn).unwrap().is_none());
        assert_eq!(super::super::history(&conn, &new_target).unwrap().len(), 1);
    }
}
