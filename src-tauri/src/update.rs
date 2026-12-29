use std::cmp::Ordering;
use std::time::Duration;

use reqwest::header::{ACCEPT, USER_AGENT};
use reqwest::Client;
use reqwest::Url;
use rusqlite::OptionalExtension;
use semver::Version;
use serde::Serialize;
use serde_json::Value;
use tauri::{AppHandle, State};

use crate::Database;

/// GitHub 公共 API 中本仓库最新 release 的地址。
const LATEST_RELEASE_URL: &str =
    "https://api.github.com/repos/sleepman2/beidanci/releases/latest";

/// 远端地址异常时退回的 release 页面，避免把用户带到非预期站点。
const RELEASE_PAGE_FALLBACK: &str = "https://github.com/sleepman2/beidanci/releases/latest";

/// 允许打开为 release 页的地址前缀，只接受本仓库的 releases 页面。
const RELEASE_PAGE_PREFIX: &str = "https://github.com/sleepman2/beidanci/releases/";

/// 检查请求的连接超时。实测本机正常请求约 2.4 秒，5 秒足够覆盖建立连接。
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);

/// 检查请求的整体超时。超过后放弃本次检查，不阻塞启动流程。
const REQUEST_TIMEOUT: Duration = Duration::from_secs(8);

/// 忽略版本先按语义化版本解析再保存，长度上限只用于拒绝异常超长输入。
const IGNORED_VERSION_MAX_LEN: usize = 256;

/// 首次调用时建表，旧库无需迁移；只保存一条被用户忽略的版本记录。
const UPDATE_SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS update_preferences (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    ignored_version TEXT NOT NULL
);";

/// 数据库不可用或读写失败时返回给前端的统一消息。
const DATABASE_ERROR: &str = "无法读写更新偏好数据库。";

/// 传给前端的可用更新，只包含提示条需要展示的信息。
#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateInfo {
    /// release 标签原文，例如 v0.2.8，用于直接展示。
    tag: String,
    /// 归一化后的版本号，例如 0.2.8，忽略此版本时回传。
    version: String,
    /// 由系统浏览器打开的 release 页面地址。
    url: String,
}

/// GitHub release 响应中参与判断的字段，其余字段一律忽略。
#[derive(Debug, PartialEq, Eq)]
struct RemoteRelease {
    /// release 标签原文，例如 v0.2.8。
    tag: String,
    /// 去掉可选 v 前缀后可解析的版本号。
    version: Version,
    /// release 页面地址，已校验或已回退。
    url: String,
}

/// 读取远端响应并转成只含有效字段的 release；格式不符返回 None。
fn parse_release(body: &Value) -> Option<RemoteRelease> {
    // 草稿和预发布都不应提醒普通用户更新。
    if body.get("draft").and_then(Value::as_bool) != Some(false)
        || body.get("prerelease").and_then(Value::as_bool) != Some(false)
    {
        return None;
    }
    let tag = body.get("tag_name").and_then(Value::as_str)?;
    let version = parse_tag(tag)?;
    let url = body
        .get("html_url")
        .and_then(Value::as_str)
        .filter(|url| valid_release_page(url))
        .unwrap_or(RELEASE_PAGE_FALLBACK)
        .to_owned();
    Some(RemoteRelease {
        tag: tag.to_owned(),
        version,
        url,
    })
}

/// 去掉可选的前导 v 后解析语义化版本，解析失败或超长视为无法判断。
///
/// 展示和忽略共用这一个入口，保证能显示的版本一定能被忽略。
fn parse_tag(tag: &str) -> Option<Version> {
    let normalized = tag.strip_prefix('v').unwrap_or(tag);
    if normalized.len() > IGNORED_VERSION_MAX_LEN {
        return None;
    }
    Version::parse(normalized).ok()
}

/// 只接受本仓库 releases 下的 HTTPS 页面地址，其余走固定兜底地址。
///
/// 先交给 URL 解析器归一化，编码的 `..` 段在比较前已被消解，无法跳出 releases 目录。
fn valid_release_page(url: &str) -> bool {
    let Ok(parsed) = Url::parse(url) else {
        return false;
    };
    parsed.scheme() == "https"
        && parsed.host_str() == Some("github.com")
        && parsed.port().is_none()
        && parsed.username().is_empty()
        && parsed.password().is_none()
        && parsed.as_str().starts_with(RELEASE_PAGE_PREFIX)
}

/// 把忽略请求里的版本统一成与提示相同的归一化形式，无法解析时拒绝。
fn normalize_ignored_version(version: &str) -> Option<String> {
    parse_tag(version).map(|parsed| parsed.to_string())
}

/// 远端版本高于当前版本且未被忽略时返回提示信息。
fn decide(remote: RemoteRelease, current: &Version, ignored: Option<&str>) -> Option<UpdateInfo> {
    // 语义化版本比较只看优先级，构建元数据不参与，避免同版本不同构建被当成更新。
    if remote.version.cmp_precedence(current) != Ordering::Greater {
        return None;
    }
    let normalized = remote.version.to_string();
    if ignored == Some(normalized.as_str()) {
        return None;
    }
    Some(UpdateInfo {
        tag: remote.tag,
        version: normalized,
        url: remote.url,
    })
}

/// 用给定的客户端请求最新 release，便于测试注入本地地址。
///
/// 网络错误、超时、非 2xx 和格式异常都返回 Ok(None)，检查失败不打扰用户。
async fn fetch_latest(client: &Client, url: &str) -> Result<Option<RemoteRelease>, String> {
    let response = match client
        .get(url)
        .header(USER_AGENT, format!("beidanci/{}", env!("CARGO_PKG_VERSION")))
        .header(ACCEPT, "application/vnd.github+json")
        .send()
        .await
    {
        Ok(response) => response,
        Err(_) => return Ok(None),
    };
    if !response.status().is_success() {
        return Ok(None);
    }
    let body: Value = match response.json().await {
        Ok(body) => body,
        Err(_) => return Ok(None),
    };
    Ok(parse_release(&body))
}

/// 用统一超时策略构建检查客户端；构建失败时静默放弃。
fn build_client() -> Option<Client> {
    Client::builder()
        .connect_timeout(CONNECT_TIMEOUT)
        .timeout(REQUEST_TIMEOUT)
        .build()
        .ok()
}

/// 读取已忽略版本；表不存在时视为从未忽略。
fn read_ignored(conn: &rusqlite::Connection) -> Result<Option<String>, String> {
    conn.execute_batch(UPDATE_SCHEMA)
        .map_err(|_| DATABASE_ERROR.to_owned())?;
    conn.query_row(
        "SELECT ignored_version FROM update_preferences WHERE id = 1",
        [],
        |row| row.get::<_, String>(0),
    )
    .optional()
    .map_err(|_| DATABASE_ERROR.to_owned())
}

/// 覆盖保存被用户忽略的版本。
fn write_ignored(conn: &rusqlite::Connection, version: &str) -> Result<(), String> {
    conn.execute_batch(UPDATE_SCHEMA)
        .map_err(|_| DATABASE_ERROR.to_owned())?;
    conn.execute(
        "INSERT INTO update_preferences (id, ignored_version) VALUES (1, ?1)
         ON CONFLICT (id) DO UPDATE SET ignored_version = excluded.ignored_version",
        [version],
    )
    .map_err(|_| DATABASE_ERROR.to_owned())?;
    Ok(())
}

/// 在启动后检查一次 GitHub 最新 release。
///
/// 只在发现比当前版本更新的正式版且用户未忽略该版本时返回 Some。
#[tauri::command]
pub async fn update_check(
    app: AppHandle,
    db: State<'_, Database>,
) -> Result<Option<UpdateInfo>, String> {
    let current = app.package_info().version.clone();
    // 只在读取忽略记录期间持有数据库锁，网络请求开始前释放。
    let ignored = {
        let conn = db
            .inner()
            .0
            .lock()
            .map_err(|_| DATABASE_ERROR.to_owned())?;
        read_ignored(&conn)?
    };
    let Some(client) = build_client() else {
        return Ok(None);
    };
    let Some(remote) = fetch_latest(&client, LATEST_RELEASE_URL).await? else {
        return Ok(None);
    };
    Ok(decide(remote, &current, ignored.as_deref()))
}

/// 记住当前版本，下次启动不再为它显示更新提示。
#[tauri::command]
pub fn update_ignore(db: State<'_, Database>, version: String) -> Result<(), String> {
    let Some(normalized) = normalize_ignored_version(&version) else {
        return Err("要忽略的版本号格式无效。".to_owned());
    };
    let conn = db
        .inner()
        .0
        .lock()
        .map_err(|_| DATABASE_ERROR.to_owned())?;
    write_ignored(&conn, &normalized)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::thread;

    /// 构造一个内容完整的最新 release 响应。
    fn release_body(tag: &str) -> Value {
        serde_json::json!({
            "tag_name": tag,
            "draft": false,
            "prerelease": false,
            "html_url": "https://github.com/sleepman2/beidanci/releases/tag/v0.2.8",
            "body": "notes",
            "assets": [{"name": "beidanci-lite-x64-setup.exe"}],
        })
    }

    /// 模拟当前安装的版本。
    fn current(version: &str) -> Version {
        Version::parse(version).unwrap()
    }

    #[test]
    /// 高于当前版本的正式版应返回提示信息。
    fn newer_release_is_reported() {
        let remote = parse_release(&release_body("v0.2.8")).unwrap();
        let info = decide(remote, &current("0.2.7"), None).unwrap();
        assert_eq!(info.tag, "v0.2.8");
        assert_eq!(info.version, "0.2.8");
        assert_eq!(
            info.url,
            "https://github.com/sleepman2/beidanci/releases/tag/v0.2.8"
        );
    }

    #[test]
    /// 相同、更旧、草稿、预发布和非法标签都不提示。
    fn same_older_draft_prerelease_and_invalid_tags_are_ignored() {
        let same = parse_release(&release_body("v0.2.7")).unwrap();
        assert!(decide(same, &current("0.2.7"), None).is_none());
        let older = parse_release(&release_body("v0.2.6")).unwrap();
        assert!(decide(older, &current("0.2.7"), None).is_none());
        let ignored = parse_release(&release_body("v0.3.0")).unwrap();
        assert!(decide(ignored, &current("0.2.7"), Some("0.3.0")).is_none());
        for body in [
            serde_json::json!({"tag_name": "v0.2.8", "draft": true, "prerelease": false}),
            serde_json::json!({"tag_name": "v0.2.8", "draft": false, "prerelease": true}),
            serde_json::json!({"tag_name": "not-a-version", "draft": false, "prerelease": false}),
            serde_json::json!({"draft": false, "prerelease": false}),
            serde_json::json!({"tag_name": 7, "draft": false, "prerelease": false}),
        ] {
            assert!(parse_release(&body).is_none());
        }
    }

    #[test]
    /// 外部域名、缺失链接和编码路径绕行都退回固定 release 页。
    fn foreign_or_missing_release_url_falls_back() {
        let mut body = release_body("v0.2.8");
        body["html_url"] = serde_json::json!("https://evil.example/releases/tag/v0.2.8");
        assert_eq!(parse_release(&body).unwrap().url, RELEASE_PAGE_FALLBACK);
        let mut body = release_body("v0.2.8");
        body.as_object_mut().unwrap().remove("html_url");
        assert_eq!(parse_release(&body).unwrap().url, RELEASE_PAGE_FALLBACK);
        let mut body = release_body("v0.2.8");
        body["html_url"] = serde_json::json!(
            "https://github.com/sleepman2/beidanci/releases/%2e%2e/%2e%2e/%2e%2e/login"
        );
        assert_eq!(parse_release(&body).unwrap().url, RELEASE_PAGE_FALLBACK);
        let mut body = release_body("v0.2.8");
        body["html_url"] = serde_json::json!("http://github.com/sleepman2/beidanci/releases/tag/v0.2.8");
        assert_eq!(parse_release(&body).unwrap().url, RELEASE_PAGE_FALLBACK);
    }

    #[test]
    /// 忽略某一版本只压住该版本，更新的版本仍会提示。
    fn ignored_version_suppresses_only_that_version() {
        let remote = parse_release(&release_body("v0.2.8")).unwrap();
        assert!(decide(remote, &current("0.2.7"), Some("0.2.8")).is_none());
        let newer = parse_release(&release_body("v0.2.9")).unwrap();
        assert_eq!(decide(newer, &current("0.2.7"), Some("0.2.8")).unwrap().version, "0.2.9");
    }

    #[test]
    /// 忽略入参必须是可解析的语义化版本，并归一化成与提示一致的形式。
    fn ignored_version_input_is_bounded() {
        assert_eq!(normalize_ignored_version("0.2.8").as_deref(), Some("0.2.8"));
        assert_eq!(normalize_ignored_version("v0.2.8").as_deref(), Some("0.2.8"));
        assert_eq!(
            normalize_ignored_version("0.2.8-beta.1+build.5").as_deref(),
            Some("0.2.8-beta.1+build.5")
        );
        assert_eq!(normalize_ignored_version(""), None);
        assert_eq!(normalize_ignored_version("0.2.8 "), None);
        assert_eq!(normalize_ignored_version("0.2.8\n"), None);
        assert_eq!(normalize_ignored_version("abc"), None);
        assert_eq!(normalize_ignored_version(&"1".repeat(257)), None);
        assert_eq!(normalize_ignored_version("v0.2.8;drop"), None);
    }

    #[test]
    /// 构建元数据不参与优先级比较，同版本不同构建不算更新。
    fn build_metadata_does_not_count_as_newer() {
        let same_build = parse_release(&release_body("v0.2.7+build.1")).unwrap();
        assert!(decide(same_build, &current("0.2.7"), None).is_none());
        let newer_build = parse_release(&release_body("v0.2.8+build.1")).unwrap();
        assert!(decide(newer_build, &current("0.2.7"), None).is_some());
    }

    /// 启动只应答一次的本地 HTTP 服务，返回 200 或指定状态码。
    fn serve_once(status: u16, body: &str) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let body = body.to_owned();
        thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buffer = [0u8; 4096];
            let _ = stream.read(&mut buffer);
            let reason = if status == 200 { "OK" } else { "Not Found" };
            let response = format!(
                "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\n\
                 Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(response.as_bytes());
            let _ = stream.flush();
        });
        format!("http://{address}/releases/latest")
    }

    /// 复用生产客户端的超时设置，测试与真实请求保持同一套参数。
    fn test_client() -> Client {
        build_client().unwrap()
    }

    #[tokio::test]
    /// 正常 200 响应应被解析成可比较的远端版本。
    async fn http_success_is_parsed() {
        let url = serve_once(200, &release_body("v0.2.8").to_string());
        let remote = fetch_latest(&test_client(), &url).await.unwrap().unwrap();
        assert_eq!(remote.tag, "v0.2.8");
        assert_eq!(remote.version, current("0.2.8"));
    }

    #[tokio::test]
    /// 非 2xx、非 JSON 和连接失败都静默返回无更新。
    async fn http_failures_are_silent() {
        // 用合法的新版正文配 403、404，确保“静默”来自状态码判断而不是正文缺少字段。
        for status in [403, 404] {
            let url = serve_once(status, &release_body("v0.2.8").to_string());
            assert!(fetch_latest(&test_client(), &url).await.unwrap().is_none());
        }
        let url = serve_once(200, "not json");
        assert!(fetch_latest(&test_client(), &url).await.unwrap().is_none());
        assert!(fetch_latest(&test_client(), "http://127.0.0.1:1/releases/latest").await.unwrap().is_none());
    }

    #[test]
    /// 忽略记录首次建表、可覆盖写入并在下次读取时保持一致。
    fn ignored_version_round_trips_through_database() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        assert_eq!(read_ignored(&conn).unwrap(), None);
        write_ignored(&conn, "0.2.8").unwrap();
        assert_eq!(read_ignored(&conn).unwrap().as_deref(), Some("0.2.8"));
        write_ignored(&conn, "0.3.0").unwrap();
        assert_eq!(read_ignored(&conn).unwrap().as_deref(), Some("0.3.0"));
    }
}
