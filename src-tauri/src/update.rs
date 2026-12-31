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

/// 读写忽略记录失败时的消息，更新检查将失败映射成错误码。
const DATABASE_ERROR: &str = "无法读写更新偏好数据库。";

/// 传给前端的新版信息，启动提示和关于页共用。
#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateInfo {
    /// release 标签原文，例如 v0.2.8，用于直接展示。
    tag: String,
    /// 归一化后的版本号，例如 0.2.8，忽略此版本时回传。
    version: String,
    /// 由系统浏览器打开的 release 页面地址。
    url: String,
    /// 用户是否已忽略此版本，仅影响启动提示。
    ignored: bool,
}

/// 检查失败的错误码，供前端区分检查失败与已是最新版。
#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum UpdateCheckError {
    /// 连接、超时或读取响应失败。
    Transport,
    /// 发布服务返回非成功的 HTTP 状态。
    Service,
    /// 响应不能用来判断最新正式版。
    InvalidRelease,
    /// 无法读取本地忽略记录。
    Database,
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
    // 草稿、预发布或缺少发布状态时，无法确认最新正式版。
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

/// 远端版本更高时返回新版信息，并标明是否被忽略。
fn decide(remote: RemoteRelease, current: &Version, ignored: Option<&str>) -> Option<UpdateInfo> {
    // 语义化版本比较只看优先级，构建元数据不参与，避免同版本不同构建被当成更新。
    if remote.version.cmp_precedence(current) != Ordering::Greater {
        return None;
    }
    let normalized = remote.version.to_string();
    Some(UpdateInfo {
        ignored: ignored == Some(normalized.as_str()),
        tag: remote.tag,
        version: normalized,
        url: remote.url,
    })
}

/// 请求最新正式版。只有有效响应才交给版本比较。
async fn fetch_latest(client: &Client, url: &str) -> Result<RemoteRelease, UpdateCheckError> {
    let response = client
        .get(url)
        .header(
            USER_AGENT,
            format!("beidanci/{}", env!("CARGO_PKG_VERSION")),
        )
        .header(ACCEPT, "application/vnd.github+json")
        .send()
        .await
        .map_err(|_| UpdateCheckError::Transport)?;
    if !response.status().is_success() {
        return Err(UpdateCheckError::Service);
    }
    // 正文读取与 JSON 解析分开，避免连接中断或正文超时被归成格式错误。
    let bytes = response
        .bytes()
        .await
        .map_err(|_| UpdateCheckError::Transport)?;
    let body = serde_json::from_slice(&bytes).map_err(|_| UpdateCheckError::InvalidRelease)?;
    parse_release(&body).ok_or(UpdateCheckError::InvalidRelease)
}

/// 用统一超时策略构建检查客户端。
fn build_client() -> Result<Client, UpdateCheckError> {
    Client::builder()
        .connect_timeout(CONNECT_TIMEOUT)
        .timeout(REQUEST_TIMEOUT)
        .build()
        .map_err(|_| UpdateCheckError::Transport)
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

/// 检查 GitHub 最新正式版；确认远端版本相同或更旧时才返回空结果。
#[tauri::command]
pub async fn update_check(
    app: AppHandle,
    db: State<'_, Database>,
) -> Result<Option<UpdateInfo>, UpdateCheckError> {
    let current = app.package_info().version.clone();
    // 只在读取忽略记录期间持有数据库锁，网络请求开始前释放。
    let ignored = {
        let conn = db
            .inner()
            .0
            .lock()
            .map_err(|_| UpdateCheckError::Database)?;
        read_ignored(&conn).map_err(|_| UpdateCheckError::Database)?
    };
    let client = build_client()?;
    let remote = fetch_latest(&client, LATEST_RELEASE_URL).await?;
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
    /// 仅相同或更旧的有效版本可确认无更新。
    fn same_or_older_releases_show_no_update() {
        let same = parse_release(&release_body("v0.2.7")).unwrap();
        assert!(decide(same, &current("0.2.7"), None).is_none());
        let older = parse_release(&release_body("v0.2.6")).unwrap();
        assert!(decide(older, &current("0.2.7"), None).is_none());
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
    /// 忽略记录只标记对应的新版，检查仍返回该版本的信息。
    fn ignored_version_marks_only_that_version() {
        let remote = parse_release(&release_body("v0.2.8")).unwrap();
        let info = decide(remote, &current("0.2.7"), Some("0.2.8")).unwrap();
        assert_eq!(info.version, "0.2.8");
        assert!(info.ignored);
        let newer = parse_release(&release_body("v0.2.9")).unwrap();
        let info = decide(newer, &current("0.2.7"), Some("0.2.8")).unwrap();
        assert_eq!(info.version, "0.2.9");
        assert!(!info.ignored);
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
            let reason = if status == 200 { "OK" } else { "Error" };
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
        let remote = fetch_latest(&test_client(), &url).await.unwrap();
        assert_eq!(remote.tag, "v0.2.8");
        assert_eq!(remote.version, current("0.2.8"));
    }

    #[tokio::test]
    /// 区分 HTTP 错误、无法比较的响应与传输错误。
    async fn http_failures_are_reported() {
        // 用合法的新版正文覆盖限流和服务错误，确保错误来自状态码判断。
        for status in [403, 404, 429, 500, 503] {
            let url = serve_once(status, &release_body("v0.2.8").to_string());
            assert_eq!(
                fetch_latest(&test_client(), &url).await,
                Err(UpdateCheckError::Service)
            );
        }
        for body in [
            "not json",
            r#"{"tag_name":"v0.2.8","draft":true,"prerelease":false}"#,
            r#"{"tag_name":"v0.2.8","draft":false,"prerelease":true}"#,
            r#"{"tag_name":"invalid","draft":false,"prerelease":false}"#,
            r#"{"tag_name":"v0.2.8","draft":false}"#,
            r#"{"draft":false,"prerelease":false}"#,
            r#"{"tag_name":7,"draft":false,"prerelease":false}"#,
        ] {
            let url = serve_once(200, body);
            assert_eq!(
                fetch_latest(&test_client(), &url).await,
                Err(UpdateCheckError::InvalidRelease)
            );
        }
        assert_eq!(
            fetch_latest(&test_client(), "http://127.0.0.1:1/releases/latest").await,
            Err(UpdateCheckError::Transport)
        );
    }

    #[tokio::test]
    /// 本地服务已发送响应头，但迟迟不给出完整正文时应归为传输错误。
    async fn stalled_response_times_out_as_transport_error() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/releases/latest", listener.local_addr().unwrap());
        let (release_server, keep_open) = std::sync::mpsc::channel::<()>();
        let (headers_sent, headers_received) = std::sync::mpsc::channel();

        thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = [0u8; 4096];
            assert!(stream.read(&mut request).unwrap() > 0);
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 16\r\n\r\n{")
                .unwrap();
            headers_sent.send(()).unwrap();
            // 直到客户端返回才关闭连接，避免把提前断开当成超时。
            let _ = keep_open.recv();
        });

        let client = Client::builder()
            .no_proxy()
            .timeout(Duration::from_millis(250))
            .build()
            .unwrap();
        let result = fetch_latest(&client, &url).await;
        drop(release_server);

        headers_received.try_recv().unwrap();
        assert_eq!(result, Err(UpdateCheckError::Transport));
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
