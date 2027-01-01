use std::{
    collections::{HashMap, HashSet},
    io::{Read, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Arc, Mutex,
    },
    thread::{self, JoinHandle},
    time::Duration,
};

use serde_json::{json, Value};

use super::*;

/// 测试服务收到的原始 HTTP 请求。
#[derive(Clone)]
struct MockRequest {
    /// HTTP 方法。
    method: String,
    /// 未经重写的请求目标，包含路径和查询串。
    target: String,
    /// 小写字段名对应的请求头。
    headers: HashMap<String, String>,
    /// 完整请求体。
    body: Vec<u8>,
}

/// 测试服务返回的原始 HTTP 响应。
struct MockResponse {
    /// 状态码。
    status: u16,
    /// 响应头。
    headers: Vec<(String, String)>,
    /// 响应体。
    body: Vec<u8>,
}

impl MockResponse {
    /// 创建空响应并设置状态码。
    fn new(status: u16) -> Self {
        Self {
            status,
            headers: Vec::new(),
            body: Vec::new(),
        }
    }

    /// 添加响应头并返回自身。
    fn header(mut self, name: &str, value: impl Into<String>) -> Self {
        self.headers.push((name.to_owned(), value.into()));
        self
    }

    /// 设置原始字节响应体。
    fn body(mut self, body: impl Into<Vec<u8>>) -> Self {
        self.body = body.into();
        self
    }

    /// 设置 JSON 响应体。
    fn json(self, value: Value) -> Self {
        self.header("content-type", "application/json")
            .body(serde_json::to_vec(&value).unwrap())
    }
}

type Handler = Arc<dyn Fn(MockRequest) -> MockResponse + Send + Sync>;

/// 基于本机回环地址的最小 HTTP/1.1 模拟服务。
pub(in crate::sync) struct MockServer {
    /// 监听地址。
    address: SocketAddr,
    /// 通知接收循环退出。
    stop: Arc<AtomicBool>,
    /// 接收线程句柄。
    handle: Option<JoinHandle<()>>,
}

impl MockServer {
    /// 在随机本机端口启动模拟服务。
    fn start(handler: Handler) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let address = listener.local_addr().unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_flag = Arc::clone(&stop);
        let handle = thread::spawn(move || loop {
            if stop_flag.load(Ordering::SeqCst) {
                break;
            }
            match listener.accept() {
                Ok((stream, _)) => {
                    if stop_flag.load(Ordering::SeqCst) {
                        break;
                    }
                    let callback = Arc::clone(&handler);
                    thread::spawn(move || serve_connection(stream, callback));
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(2));
                }
                Err(_) => break,
            }
        });
        Self {
            address,
            stop,
            handle: Some(handle),
        }
    }

    /// 生成带协议和端口的本机地址。
    pub(in crate::sync) fn origin(&self) -> String {
        format!("http://{}", self.address)
    }
}

impl Drop for MockServer {
    /// 唤醒接收线程并等待其安全退出。
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(self.address);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

/// 读取单个请求，调用处理函数并关闭连接。
fn serve_connection(mut stream: TcpStream, handler: Handler) {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(3)));
    let Some(request) = read_request(&mut stream) else {
        return;
    };
    let response = handler(request);
    let reason = match response.status {
        200 => "OK",
        201 => "Created",
        204 => "No Content",
        301 => "Moved Permanently",
        302 => "Found",
        303 => "See Other",
        307 => "Temporary Redirect",
        308 => "Permanent Redirect",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        409 => "Conflict",
        412 => "Precondition Failed",
        422 => "Unprocessable Entity",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        _ => "Status",
    };
    let mut head = format!(
        "HTTP/1.1 {} {}\r\nConnection: close\r\n",
        response.status, reason
    );
    for (name, value) in &response.headers {
        head.push_str(name);
        head.push_str(": ");
        head.push_str(value);
        head.push_str("\r\n");
    }
    if response.status != 204 {
        head.push_str(&format!("Content-Length: {}\r\n", response.body.len()));
    }
    head.push_str("\r\n");
    let _ = stream.write_all(head.as_bytes());
    if response.status != 204 {
        let _ = stream.write_all(&response.body);
    }
    let _ = stream.flush();
}

/// 从 TCP 流解析请求行、请求头和 Content-Length 正文。
fn read_request(stream: &mut TcpStream) -> Option<MockRequest> {
    let mut data = Vec::new();
    let mut buffer = [0u8; 8192];
    let header_end = loop {
        if let Some(position) = find_bytes(&data, b"\r\n\r\n") {
            break position;
        }
        let read = stream.read(&mut buffer).ok()?;
        if read == 0 {
            return None;
        }
        data.extend_from_slice(&buffer[..read]);
        if data.len() > 2 * 1024 * 1024 {
            return None;
        }
    };
    let head = String::from_utf8_lossy(&data[..header_end]).into_owned();
    let mut lines = head.split("\r\n");
    let mut request_line = lines.next()?.split_whitespace();
    let method = request_line.next()?.to_owned();
    let target = request_line.next()?.to_owned();
    let mut headers = HashMap::new();
    for line in lines {
        let (name, value) = line.split_once(':')?;
        headers.insert(name.trim().to_ascii_lowercase(), value.trim().to_owned());
    }
    let length = headers
        .get("content-length")
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(0);
    let body_start = header_end + 4;
    while data.len() < body_start + length {
        let read = stream.read(&mut buffer).ok()?;
        if read == 0 {
            return None;
        }
        data.extend_from_slice(&buffer[..read]);
    }
    Some(MockRequest {
        method,
        target,
        headers,
        body: data[body_start..body_start + length].to_vec(),
    })
}

/// 在字节串中查找连续模式。
fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

/// 构建测试配置，空目录用于检查默认 beidanci 行为。
fn base_config(kind: &str, endpoint: &str) -> Config {
    Config {
        kind: kind.to_owned(),
        endpoint: endpoint.to_owned(),
        username: String::new(),
        region: String::new(),
        bucket: String::new(),
        user_agent: String::new(),
        repo: String::new(),
        branch: String::new(),
        path: String::new(),
        startup: true,
        exit: true,
        hide: true,
        show: true,
    }
}

/// 构建 WebDAV 测试配置。
pub(in crate::sync) fn webdav_config(endpoint: &str) -> Config {
    let mut config = base_config("webdav", endpoint);
    config.username = "user".into();
    config
}

/// 构建 S3 测试配置。
fn s3_config(endpoint: &str) -> Config {
    let mut config = base_config("s3", endpoint);
    config.username = "access".into();
    config.region = "us-east-1".into();
    config.bucket = "bucket".into();
    config.user_agent = "rclone/v1.6".into();
    config
}

/// 构建 GitHub 测试配置。
fn github_config(endpoint: &str) -> Config {
    let mut config = base_config("github", endpoint);
    config.repo = "owner/repo".into();
    config.branch = "main".into();
    config
}

/// WebDAV 测试服务的内存状态。
#[derive(Default)]
pub(in crate::sync) struct DavState {
    /// 已存在的集合路径。
    collections: HashSet<String>,
    /// 文件内容与当前强 ETag。
    files: HashMap<String, (Vec<u8>, String)>,
    /// 每次写入递增以产生新 ETag。
    version: u32,
}

/// 启动支持鉴权、目录、条件写和同源重定向的 WebDAV 模拟服务。
pub(in crate::sync) fn start_webdav() -> (MockServer, Arc<Mutex<DavState>>) {
    let state = Arc::new(Mutex::new(DavState::default()));
    let shared = Arc::clone(&state);
    let server = MockServer::start(Arc::new(move |request| {
        if request.headers.get("authorization").map(String::as_str)
            != Some("Basic dXNlcjpzZWNyZXQ=")
        {
            return MockResponse::new(401);
        }
        let target = request.target.split('?').next().unwrap_or(&request.target);
        if let Some(rest) = target.strip_prefix("/redirect/") {
            return MockResponse::new(307).header("location", format!("/dav/{rest}"));
        }
        let Some(path) = target.strip_prefix("/dav/") else {
            return MockResponse::new(404);
        };
        let mut guard = shared.lock().unwrap();
        match request.method.as_str() {
            "MKCOL" => {
                let collection = path.trim_end_matches('/').to_owned();
                if guard.collections.insert(collection) {
                    MockResponse::new(201)
                } else {
                    MockResponse::new(405)
                }
            }
            "PUT" => {
                let if_none = request.headers.get("if-none-match").map(String::as_str);
                let if_match = request.headers.get("if-match").map(String::as_str);
                match (if_none, if_match) {
                    (Some("*"), None) if guard.files.contains_key(path) => MockResponse::new(412),
                    (Some("*"), None) => {
                        guard.version += 1;
                        let tag = format!("\"dav-{}\"", guard.version);
                        guard.files.insert(path.to_owned(), (request.body, tag));
                        MockResponse::new(201)
                    }
                    (None, Some(expected))
                        if guard
                            .files
                            .get(path)
                            .is_some_and(|(_, actual)| actual == expected) =>
                    {
                        guard.version += 1;
                        let tag = format!("\"dav-{}\"", guard.version);
                        guard.files.insert(path.to_owned(), (request.body, tag));
                        MockResponse::new(204)
                    }
                    (None, Some(_)) => MockResponse::new(412),
                    _ => MockResponse::new(400),
                }
            }
            "GET" => match guard.files.get(path) {
                Some((bytes, tag)) => MockResponse::new(200)
                    .header("etag", tag.clone())
                    .body(bytes.clone()),
                None => MockResponse::new(404),
            },
            "DELETE" => {
                if guard.files.remove(path).is_some() {
                    MockResponse::new(204)
                } else {
                    MockResponse::new(404)
                }
            }
            _ => MockResponse::new(400),
        }
    }));
    (server, state)
}

/// 验证 WebDAV 默认目录、重定向、条件写、读取和探测清理。
#[tokio::test]
async fn webdav_round_trip_and_conditional_probe() {
    let (server, state) = start_webdav();
    let endpoint = format!("{}/redirect/", server.origin());
    let remote = Remote::new(webdav_config(&endpoint), "secret".into()).unwrap();
    assert_eq!(remote.path, vec!["beidanci"]);

    remote
        .put("one.json", b"first".to_vec(), None)
        .await
        .unwrap();
    let (bytes, first_tag) = remote.get("one.json").await.unwrap().unwrap();
    assert_eq!(bytes, b"first");
    assert_eq!(
        remote.put("one.json", b"again".to_vec(), None).await,
        Err("conflict".into())
    );
    assert_eq!(
        remote
            .put("one.json", b"stale".to_vec(), Some("\"dav-0\""))
            .await,
        Err("conflict".into())
    );
    remote
        .put("one.json", b"second".to_vec(), Some(&first_tag))
        .await
        .unwrap();
    let (bytes, second_tag) = remote.get("one.json").await.unwrap().unwrap();
    assert_eq!(bytes, b"second");
    assert_ne!(first_tag, second_tag);

    remote.test().await.unwrap();
    let guard = state.lock().unwrap();
    assert!(guard.collections.contains("beidanci"));
    assert_eq!(guard.files.len(), 1);
    assert_eq!(guard.files.get("beidanci/one.json").unwrap().0, b"second");
}

/// 验证 WebDAV 拒绝弱 ETag、超大文件与泄露原始错误正文。
#[tokio::test]
async fn webdav_rejects_weak_etag_large_file_and_redacts_error() {
    let weak = MockServer::start(Arc::new(|_| {
        MockResponse::new(200)
            .header("etag", "W/\"weak\"")
            .body(b"data".to_vec())
    }));
    let remote = Remote::new(webdav_config(&weak.origin()), "secret".into()).unwrap();
    let error = remote.webdav_get_raw("one.json").await.unwrap_err();
    assert!(error.contains("弱 ETag"));

    let huge = MockServer::start(Arc::new(|_| {
        MockResponse::new(200)
            .header("etag", "\"strong\"")
            .body(vec![b'x'; MAX_FILE_BYTES])
    }));
    let remote = Remote::new(webdav_config(&huge.origin()), "secret".into()).unwrap();
    let error = remote.webdav_get_raw("one.json").await.unwrap_err();
    assert!(error.contains("响应体过大"));

    let secret_text = "server-echo-secret-value";
    let failing = MockServer::start(Arc::new(move |_| {
        MockResponse::new(500).body(format!("echo {secret_text}").into_bytes())
    }));
    let remote = Remote::new(webdav_config(&failing.origin()), secret_text.into()).unwrap();
    let error = remote.webdav_get_raw("one.json").await.unwrap_err();
    assert!(!error.contains(secret_text));
    assert!(error.contains("HTTP 500"));
}

/// 验证 Apache 刚写入后返回的弱 ETag 会等待并重试取得强 ETag。
#[tokio::test]
async fn webdav_retries_weak_etag_after_write() {
    let calls = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&calls);
    let server = MockServer::start(Arc::new(move |_| {
        let call = counter.fetch_add(1, Ordering::SeqCst);
        let etag = if call == 0 { "W/\"fresh\"" } else { "\"fresh\"" };
        MockResponse::new(200)
            .header("etag", etag)
            .body(b"data".to_vec())
    }));
    let remote = Remote::new(webdav_config(&server.origin()), "secret".into()).unwrap();
    let (bytes, etag) = remote.webdav_get_raw("one.json").await.unwrap().unwrap();
    assert_eq!(bytes, b"data");
    assert_eq!(etag, "\"fresh\"");
    assert_eq!(calls.load(Ordering::SeqCst), 2);
}

/// S3 测试期间共享的请求记录与对象状态。
#[derive(Default)]
struct S3State {
    /// 已写入对象的内容与 ETag。
    files: Mutex<HashMap<String, (Vec<u8>, String)>>,
    /// 是否已经返回过一次区域重定向。
    redirected: AtomicBool,
    /// 收到请求时用于确认重新签名的区域。
    signed_regions: Mutex<Vec<String>>,
    /// 收到请求时记录原始客户端标识，供检查覆盖与重签名行为。
    user_agents: Mutex<Vec<String>>,
}

/// 独立验算测试服务收到的 SigV4 授权头。
fn verify_s3_signature(request: &MockRequest, secret: &str, region: &str) -> bool {
    let Some(authorization) = request.headers.get("authorization") else {
        return false;
    };
    let mut parts = authorization.split(", ");
    let Some(credential) = parts
        .next()
        .and_then(|part| part.strip_prefix("AWS4-HMAC-SHA256 Credential="))
    else {
        return false;
    };
    let Some(signed_headers) = parts
        .next()
        .and_then(|part| part.strip_prefix("SignedHeaders="))
    else {
        return false;
    };
    let Some(signature) = parts
        .next()
        .and_then(|part| part.strip_prefix("Signature="))
    else {
        return false;
    };
    let Some((access_key, scope)) = credential.split_once('/') else {
        return false;
    };
    if access_key != "access" || !scope.ends_with(&format!("/{region}/s3/aws4_request")) {
        return false;
    }
    let Some(amz_date) = request.headers.get("x-amz-date") else {
        return false;
    };
    let Some(payload_hash) = request.headers.get("x-amz-content-sha256") else {
        return false;
    };
    if payload_hash != &sha256_hex(&request.body) || !scope.starts_with(&amz_date[..8]) {
        return false;
    }
    let (path, query) = request
        .target
        .split_once('?')
        .unwrap_or((&request.target, ""));
    let mut canonical_headers = String::new();
    let names: Vec<&str> = signed_headers.split(';').collect();
    let mut sorted = names.clone();
    sorted.sort_unstable();
    if names != sorted {
        return false;
    }
    // 客户端标识一旦发送就必须参与签名，避免服务端按实际请求头校验时签名不一致。
    if request.headers.contains_key("user-agent") && !names.contains(&"user-agent") {
        return false;
    }
    for name in names {
        let Some(value) = request.headers.get(name) else {
            return false;
        };
        canonical_headers.push_str(&format!("{name}:{}\n", value.trim()));
    }
    let canonical = format!(
        "{}\n{}\n{}\n{}\n{}\n{}",
        request.method, path, query, canonical_headers, signed_headers, payload_hash
    );
    let string_to_sign = format!(
        "AWS4-HMAC-SHA256\n{}\n{}\n{}",
        amz_date,
        scope,
        sha256_hex(canonical.as_bytes())
    );
    let date = &amz_date[..8];
    let date_key = hmac_sha256(format!("AWS4{secret}").as_bytes(), date.as_bytes());
    let region_key = hmac_sha256(&date_key, region.as_bytes());
    let service_key = hmac_sha256(&region_key, b"s3");
    let signing_key = hmac_sha256(&service_key, b"aws4_request");
    hex_encode(&hmac_sha256(&signing_key, string_to_sign.as_bytes())) == signature
}

/// 启动要求路径式 SigV4、条件头和区域重签名的 S3 模拟服务。
fn start_s3() -> (MockServer, Arc<S3State>) {
    let state = Arc::new(S3State::default());
    let shared = Arc::clone(&state);
    let server = MockServer::start(Arc::new(move |request| {
        shared.user_agents.lock().unwrap().push(
            request
                .headers
                .get("user-agent")
                .cloned()
                .unwrap_or_default(),
        );
        let target = request.target.split('?').next().unwrap_or(&request.target);
        let in_redirected_path = target.starts_with("/regional/");
        let region = if in_redirected_path {
            "us-west-2"
        } else {
            "us-east-1"
        };
        if !verify_s3_signature(&request, "s3_secret", region) {
            return MockResponse::new(403);
        }
        shared
            .signed_regions
            .lock()
            .unwrap()
            .push(region.to_owned());
        if !in_redirected_path && !shared.redirected.swap(true, Ordering::SeqCst) {
            let location = format!("http://{}/regional{target}", request.headers["host"]);
            return MockResponse::new(307)
                .header("location", location)
                .header("x-amz-bucket-region", "us-west-2");
        }
        let path = target
            .trim_start_matches("/regional/")
            .trim_start_matches('/');
        let Some(key) = path.strip_prefix("bucket/") else {
            return MockResponse::new(404);
        };
        let mut files = shared.files.lock().unwrap();
        match request.method.as_str() {
            "GET" => match files.get(key) {
                Some((bytes, tag)) => MockResponse::new(200)
                    .header("etag", tag.clone())
                    .body(bytes.clone()),
                None => MockResponse::new(404),
            },
            "PUT" => {
                let if_none = request.headers.get("if-none-match").map(String::as_str);
                let if_match = request.headers.get("if-match").map(String::as_str);
                let allowed = match (if_none, if_match) {
                    (Some("*"), None) => !files.contains_key(key),
                    (None, Some(expected)) => {
                        files.get(key).is_some_and(|(_, actual)| actual == expected)
                    }
                    _ => false,
                };
                if !allowed {
                    return MockResponse::new(412);
                }
                let tag = format!("\"{}\"", sha256_hex(&request.body));
                files.insert(key.to_owned(), (request.body, tag));
                MockResponse::new(200)
            }
            "DELETE" => {
                files.remove(key);
                MockResponse::new(204)
            }
            _ => MockResponse::new(400),
        }
    }));
    (server, state)
}

/// 验证 S3 路径式 SigV4、区域重定向重签名、条件写与清理。
#[tokio::test]
async fn s3_round_trip_signature_and_conditional_probe() {
    let (server, state) = start_s3();
    let mut config = s3_config(&server.origin());
    config.user_agent = "rclone/v1.68.0".into();
    let remote = Remote::new(config, "s3_secret".into()).unwrap();
    remote
        .put("one.json", b"first".to_vec(), None)
        .await
        .unwrap();
    let (bytes, first_tag) = remote.get("one.json").await.unwrap().unwrap();
    assert_eq!(bytes, b"first");
    assert_eq!(
        remote.put("one.json", b"second".to_vec(), None).await,
        Err("conflict".into())
    );
    assert_eq!(
        remote
            .put("one.json", b"stale".to_vec(), Some("\"stale\""))
            .await,
        Err("conflict".into())
    );
    remote
        .put("one.json", b"second".to_vec(), Some(&first_tag))
        .await
        .unwrap();
    let (bytes, second_tag) = remote.get("one.json").await.unwrap().unwrap();
    assert_eq!(bytes, b"second");
    assert_ne!(first_tag, second_tag);

    remote.test().await.unwrap();
    assert!(state
        .signed_regions
        .lock()
        .unwrap()
        .iter()
        .any(|region| region == "us-west-2"));
    let agents = state.user_agents.lock().unwrap();
    assert!(agents.len() > 1);
    assert!(agents.iter().all(|agent| agent == "rclone/v1.68.0"));
    let files = state.files.lock().unwrap();
    assert_eq!(files.len(), 1);
    assert_eq!(files.get("beidanci/one.json").unwrap().0, b"second");
}

/// 默认客户端标识随请求发送，所有请求（含重签名）保持一致且纳入签名。
#[tokio::test]
async fn s3_default_user_agent_is_sent_and_signed() {
    let (server, state) = start_s3();
    let remote = Remote::new(s3_config(&server.origin()), "s3_secret".into()).unwrap();
    remote.test().await.unwrap();
    let agents = state.user_agents.lock().unwrap();
    assert!(agents.len() > 1);
    assert!(agents.iter().all(|agent| agent == "rclone/v1.6"));
}

/// 显式清空客户端标识时不主动发送，保持原有请求行为。
#[tokio::test]
async fn s3_without_user_agent_keeps_existing_headers() {
    let (server, state) = start_s3();
    let mut config = s3_config(&server.origin());
    config.user_agent.clear();
    let remote = Remote::new(config, "s3_secret".into()).unwrap();
    remote.test().await.unwrap();
    let agents = state.user_agents.lock().unwrap();
    assert!(!agents.is_empty());
    assert!(agents.iter().all(String::is_empty));
}

/// GitHub 测试服务的内存状态。
struct GithubState {
    /// 当前仓库可见性。
    private: AtomicBool,
    /// 文件内容与当前 SHA。
    files: Mutex<HashMap<String, (Vec<u8>, String)>>,
    /// 每次写入递增以生成新 SHA。
    version: AtomicUsize,
    /// 内容写入次数，用于确认公开库不会进入写流程。
    writes: AtomicUsize,
    /// 是否已对首个仓库元数据请求返回重定向。
    redirected: AtomicBool,
}

/// 启动支持私有库元数据、Contents SHA 条件和同源重定向的 GitHub 模拟服务。
fn start_github() -> (MockServer, Arc<GithubState>) {
    let state = Arc::new(GithubState {
        private: AtomicBool::new(true),
        files: Mutex::new(HashMap::new()),
        version: AtomicUsize::new(1),
        writes: AtomicUsize::new(0),
        redirected: AtomicBool::new(false),
    });
    let shared = Arc::clone(&state);
    let server = MockServer::start(Arc::new(move |request| {
        if request.headers.get("authorization").map(String::as_str)
            != Some("Bearer ghp_test_secret")
        {
            return MockResponse::new(401).body(b"echo ghp_test_secret".to_vec());
        }
        let target = request.target.split('?').next().unwrap_or(&request.target);
        if target.starts_with("/repos/") && !shared.redirected.swap(true, Ordering::SeqCst) {
            return MockResponse::new(307).header("location", format!("/moved{target}"));
        }
        let path = target.strip_prefix("/moved").unwrap_or(target);
        if request.method == "GET" && path == "/repos/owner/repo/commits/main" {
            return MockResponse::new(200).json(json!({"sha": "checked"}));
        }
        if request.method == "GET" && path == "/repos/owner/repo" {
            return MockResponse::new(200).json(json!({
                "private": shared.private.load(Ordering::SeqCst)
            }));
        }
        let Some(key) = path.strip_prefix("/repos/owner/repo/contents/") else {
            return MockResponse::new(404);
        };
        match request.method.as_str() {
            "GET" => {
                let files = shared.files.lock().unwrap();
                match files.get(key) {
                    Some((bytes, sha)) => {
                        let encoded = BASE64.encode(bytes);
                        let split = encoded.len() / 2;
                        let wrapped = format!("{}\n{}", &encoded[..split], &encoded[split..]);
                        MockResponse::new(200).json(json!({
                            "type": "file",
                            "encoding": "base64",
                            "size": bytes.len(),
                            "sha": sha,
                            "content": wrapped
                        }))
                    }
                    None => MockResponse::new(404),
                }
            }
            "PUT" => {
                shared.writes.fetch_add(1, Ordering::SeqCst);
                let payload: Value = serde_json::from_slice(&request.body).unwrap();
                assert_eq!(payload["branch"], "main");
                let expected = payload.get("sha").and_then(Value::as_str);
                let bytes = BASE64
                    .decode(payload["content"].as_str().unwrap().as_bytes())
                    .unwrap();
                let mut files = shared.files.lock().unwrap();
                let allowed = match (files.contains_key(key), expected) {
                    (false, None) => true,
                    (true, Some(sha)) => files.get(key).is_some_and(|(_, actual)| actual == sha),
                    _ => false,
                };
                if !allowed {
                    return if expected.is_none() {
                        MockResponse::new(422).json(json!({
                            "message": "Invalid request.\n\n\"sha\" wasn't supplied."
                        }))
                    } else {
                        MockResponse::new(409).json(json!({"message": "sha does not match"}))
                    };
                }
                let version = shared.version.fetch_add(1, Ordering::SeqCst);
                let sha = format!("{version:040x}");
                files.insert(key.to_owned(), (bytes, sha.clone()));
                MockResponse::new(if expected.is_some() { 200 } else { 201 })
                    .json(json!({"content": {"sha": sha}}))
            }
            "DELETE" => {
                let payload: Value = serde_json::from_slice(&request.body).unwrap();
                let expected = payload["sha"].as_str().unwrap();
                let mut files = shared.files.lock().unwrap();
                if files.get(key).is_some_and(|(_, actual)| actual == expected) {
                    files.remove(key);
                    MockResponse::new(200).json(json!({"commit": {"sha": "deleted"}}))
                } else {
                    MockResponse::new(409)
                }
            }
            _ => MockResponse::new(400),
        }
    }));
    (server, state)
}

/// 验证 GitHub 私有检查、重定向、Contents SHA 条件写和探测清理。
#[tokio::test]
async fn github_round_trip_private_check_and_conditional_probe() {
    let (server, state) = start_github();
    let remote = Remote::new(github_config(&server.origin()), "ghp_test_secret".into()).unwrap();
    remote
        .put("one.json", b"first".to_vec(), None)
        .await
        .unwrap();
    let (bytes, first_sha) = remote.get("one.json").await.unwrap().unwrap();
    assert_eq!(bytes, b"first");
    assert_eq!(
        remote.put("one.json", b"again".to_vec(), None).await,
        Err("conflict".into())
    );
    assert_eq!(
        remote
            .put(
                "one.json",
                b"stale".to_vec(),
                Some("0000000000000000000000000000000000000000")
            )
            .await,
        Err("conflict".into())
    );
    remote
        .put("one.json", b"second".to_vec(), Some(&first_sha))
        .await
        .unwrap();
    let (bytes, second_sha) = remote.get("one.json").await.unwrap().unwrap();
    assert_eq!(bytes, b"second");
    assert_ne!(first_sha, second_sha);

    remote.test().await.unwrap();
    {
        let files = state.files.lock().unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(files.get("beidanci/one.json").unwrap().0, b"second");
    }

    state.private.store(false, Ordering::SeqCst);
    let writes_before = state.writes.load(Ordering::SeqCst);
    let remote = Remote::new(github_config(&server.origin()), "ghp_test_secret".into()).unwrap();
    let error = remote.get("one.json").await.unwrap_err();
    assert!(error.contains("私有库"));
    assert_eq!(state.writes.load(Ordering::SeqCst), writes_before);
}

/// 验证 GitHub 错误响应不泄露访问令牌或服务端回显正文。
#[tokio::test]
async fn github_error_is_redacted() {
    let (server, _) = start_github();
    let secret = "ghp_test_secret_wrong_value";
    let remote = Remote::new(github_config(&server.origin()), secret.into()).unwrap();
    let error = remote.get("one.json").await.unwrap_err();
    assert!(!error.contains(secret));
    assert!(error.contains("令牌"));
}

/// 验证输入限制在访问网络之前生效，并验证默认路径及配置校验。
#[tokio::test]
async fn validates_defaults_keys_sizes_and_configuration() {
    let config = webdav_config("http://127.0.0.1:1");
    let remote = Remote::new(config, "secret".into()).unwrap();
    assert_eq!(remote.path, vec!["beidanci"]);
    for key in ["", ".", "..", "../secret", "a/b", "中文.txt", "a b.json"] {
        assert!(remote.get(key).await.is_err(), "key should fail: {key}");
    }
    assert!(remote
        .put("ok.json", vec![0u8; MAX_FILE_BYTES], None)
        .await
        .unwrap_err()
        .contains("700 KiB"));

    assert!(Remote::new(base_config("webdav", "ftp://example.com"), "x".into()).is_err());
    assert!(Remote::new(s3_config("http://127.0.0.1:1/prefix"), "x".into()).is_err());
    assert!(Remote::new(
        {
            let mut config = github_config("https://api.github.com");
            config.repo = "not-a-repo".into();
            config
        },
        "x".into()
    )
    .is_err());
    assert!(Remote::new(webdav_config("http://127.0.0.1:1"), String::new()).is_err());
    assert!(is_strong_etag("\"abc\""));
    assert!(!is_strong_etag("W/\"abc\""));
    assert!(!is_strong_etag("\"a\"b\""));
}

/// 验证同源、跨域、降级与 S3 重签名重定向策略。
#[test]
fn redirect_origin_rules_are_safe() {
    let https = Url::parse("https://sync.example.com/a").unwrap();
    let same = Url::parse("https://sync.example.com/b").unwrap();
    let cross = Url::parse("https://evil.example.com/b").unwrap();
    let downgrade = Url::parse("http://sync.example.com/b").unwrap();
    let upgrade = Url::parse("https://sync.example.com/b").unwrap();
    let http = Url::parse("http://sync.example.com/a").unwrap();
    assert!(ensure_same_origin_or_upgrade(&https, &same).is_ok());
    assert!(ensure_same_origin_or_upgrade(&https, &cross).is_err());
    assert!(ensure_same_origin_or_upgrade(&https, &downgrade).is_err());
    assert!(ensure_same_origin_or_upgrade(&http, &upgrade).is_ok());
    let other_port = Url::parse("https://sync.example.com:8443/b").unwrap();
    assert!(ensure_same_origin_or_upgrade(&http, &other_port).is_err());
}

/// 验证超时返回固定中文错误且不泄露内部地址或秘密。
#[tokio::test]
async fn timeout_is_bounded_and_redacted() {
    let server = MockServer::start(Arc::new(|_| {
        thread::sleep(Duration::from_millis(150));
        MockResponse::new(200)
            .header("etag", "\"late\"")
            .body(b"late".to_vec())
    }));
    let remote = Remote::build(
        webdav_config(&server.origin()),
        "timeout-secret-value".into(),
        Duration::from_millis(30),
    )
    .unwrap();
    let error = remote.webdav_get_raw("one.json").await.unwrap_err();
    assert!(error.contains("超时"));
    assert!(!error.contains("timeout-secret-value"));
    assert!(!error.contains(&server.origin()));
}

/// 验证外部版本令牌不能注入控制字符或过长内容。
#[test]
fn rejects_unsafe_versions() {
    assert!(!valid_version_token(""));
    assert!(!valid_version_token("abc\r\nX-Test: bad"));
    assert!(!valid_version_token(&"a".repeat(129)));
    assert!(valid_version_token(&"a".repeat(128)));
}
