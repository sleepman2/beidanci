use std::time::Duration;

use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
use hmac::{Hmac, Mac};
use percent_encoding::{utf8_percent_encode, AsciiSet, NON_ALPHANUMERIC};
use reqwest::{
    header::{
        self, HeaderName, HeaderValue, ACCEPT, AUTHORIZATION, CONTENT_TYPE, ETAG, LOCATION,
        USER_AGENT,
    },
    Client, Method, Response, StatusCode, Url,
};
use serde::Deserialize;
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use time::{format_description::FormatItem, macros::format_description, OffsetDateTime, UtcOffset};
use tokio::sync::OnceCell;
use uuid::Uuid;

use super::settings::Config;

/// 单个同步文件严格小于 700 KiB。
const MAX_FILE_BYTES: usize = 700 * 1024;

/// GitHub Contents 返回的是带元数据的 Base64 JSON，需预留编码膨胀。
const MAX_GITHUB_RESPONSE: usize = 2 * 1024 * 1024;

/// 仅用于读取服务端有限错误信息以区分 GitHub 条件写冲突。
const MAX_ERROR_EXCERPT: usize = 32 * 1024;

/// 默认同步目录，与设置层缺省值保持一致。
const DEFAULT_PATH: &str = "beidanci";

/// GitHub 公共 API 的默认地址。
const GITHUB_API: &str = "https://api.github.com";

/// 禁止重定向携带请求体与凭据无限跳转。
const MAX_REDIRECTS: usize = 5;

/// 连接建立最多等待八秒。
const CONNECT_TIMEOUT: Duration = Duration::from_secs(8);

/// 单次请求连同响应体读取最多等待三十秒。
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

/// Apache 在文件修改后 1 秒内返回弱 ETag，等待略超过该窗口后再重试 GET。
const WEAK_ETAG_RETRY_DELAY: Duration = Duration::from_millis(1100);

/// 保留 RFC 3986 非保留字符，其余字节按 UTF-8 百分号编码。
const COMPONENT_ENCODE_SET: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'_')
    .remove(b'.')
    .remove(b'~');

/// AWS SigV4 的时间戳格式，固定使用 UTC。
const AMZ_TIME_FORMAT: &[FormatItem<'_>] =
    format_description!("[year][month][day]T[hour][minute][second]Z");

/// 当前远端协议类型。
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// WebDAV 文件服务。
    WebDav,
    /// Amazon S3 或兼容对象存储。
    S3,
    /// GitHub 私有仓库 Contents API。
    GitHub,
}

/// 一轮同步共享连接池和私有仓库检查结果。
pub struct Remote {
    /// 禁用了自动重定向的共享 HTTP 客户端。
    client: Client,
    /// 调用方提供并已校验的同步配置。
    config: Config,
    /// 独立传入且绝不写入日志或错误文本的凭据。
    secret: String,
    /// 当前协议类型。
    kind: Kind,
    /// 已规范化为目录路径前缀的同步目录。
    path: Vec<String>,
    /// 规范化后的服务基地址。
    base: Url,
    /// 一轮读写只查询一次私有仓库状态，下一轮重新检查。
    capability: OnceCell<()>,
}

/// GitHub 仓库元数据中与隐私校验有关的字段。
#[derive(Deserialize)]
struct RepoInfo {
    /// GitHub 明确返回 true 才允许同步。
    #[serde(default)]
    private: bool,
    /// 仓库明确报告账号只读时，保存前直接提示。
    permissions: Option<RepoPermissions>,
}

/// GitHub 仓库可选的账号权限信息。
#[derive(Deserialize)]
struct RepoPermissions {
    /// 当前用户是否有推送权限。
    push: Option<bool>,
}

/// GitHub Contents 响应中与文件内容和版本有关的字段。
#[derive(Deserialize)]
struct ContentInfo {
    /// 文件内容或目录对象；目录对象会导致反序列化失败。
    sha: Option<String>,
    /// 内联返回的 Base64 文件内容。
    content: Option<String>,
    /// 内容编码，正常文件应为 base64。
    encoding: Option<String>,
    /// 对象类型，正常文件应为 file。
    #[serde(rename = "type")]
    kind: Option<String>,
    /// 原始文件字节数，可在解码前拒绝超大文件。
    size: Option<u64>,
}

impl Remote {
    /// 校验配置和凭据并创建传输对象；此处不访问网络。
    pub fn new(config: Config, secret: String) -> Result<Self, String> {
        Self::build(config, secret, REQUEST_TIMEOUT)
    }

    /// 使用统一超时策略构建客户端，错误只返回固定文本。
    fn build(config: Config, secret: String, timeout: Duration) -> Result<Self, String> {
        let kind = parse_kind(&config.kind)?;
        if secret.is_empty() {
            return Err("同步凭据不能为空。".into());
        }
        let path = normalize_path(&config.path)?;
        let base = normalize_endpoint(kind, &config)?;
        validate_protocol_fields(kind, &config, &secret)?;
        let client = Client::builder()
            .connect_timeout(CONNECT_TIMEOUT)
            .timeout(timeout)
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|_| "无法初始化同步网络连接。".to_owned())?;
        Ok(Self {
            client,
            config,
            secret,
            kind,
            path,
            base,
            capability: OnceCell::new(),
        })
    }

    /// 读取指定扁平文件；不存在返回 None，成功返回内容与协议版本令牌。
    pub async fn get(&self, key: &str) -> Result<Option<(Vec<u8>, String)>, String> {
        validate_key(key)?;
        self.prepare().await?;
        match self.kind {
            Kind::WebDav => self.webdav_get_raw(key).await,
            Kind::S3 => self.s3_get_raw(key).await,
            Kind::GitHub => self.github_get_raw(key).await,
        }
    }

    /// 条件写入文件；None 仅允许创建，Some 仅在版本仍匹配时覆盖。
    pub async fn put(
        &self,
        key: &str,
        bytes: Vec<u8>,
        expected: Option<&str>,
    ) -> Result<(), String> {
        validate_key(key)?;
        validate_file_size(bytes.len())?;
        self.prepare().await?;
        match self.kind {
            Kind::WebDav => self.webdav_put_raw(key, bytes, expected).await,
            Kind::S3 => self.s3_put_raw(key, bytes, expected).await,
            Kind::GitHub => self.github_put_raw(key, bytes, expected).await,
        }
    }

    /// 保存前验证条件写，GitHub 只读检查仓库和分支，避免测试产生提交记录。
    pub async fn test(&self) -> Result<(), String> {
        if self.kind == Kind::GitHub {
            self.prepare().await?;
            let mut url = github_repo_url(&self.base, &self.config.repo)?;
            url.path_segments_mut()
                .map_err(|_| "仓库地址错误")?
                .push("commits")
                .push(&self.config.branch);
            let response = self.github_send(Method::GET, url, None).await?;
            return match response.status() {
                StatusCode::OK => Ok(()),
                StatusCode::NOT_FOUND | StatusCode::CONFLICT => {
                    Err("请先在 GitHub 私有仓库中创建指定分支。".into())
                }
                status => Err(github_status_error(status, true)),
            };
        }
        if self.kind == Kind::WebDav {
            self.webdav_ensure_directories().await?;
        }
        let key = format!("beidanci-probe-{}.tmp", Uuid::new_v4().simple());
        self.put(&key, b"first".to_vec(), None).await?;
        let result = self.probe_conditional(&key).await;
        let cleanup = match self.kind {
            Kind::WebDav => self.webdav_delete_raw(&key).await,
            Kind::S3 => self.s3_delete_raw(&key).await,
            Kind::GitHub => unreachable!(),
        };
        result.and(cleanup)
    }

    /// WebDAV 和 S3 在保存配置时验证能力，日常同步只读写实际变更。
    async fn prepare(&self) -> Result<(), String> {
        if self.kind == Kind::GitHub {
            self.capability
                .get_or_try_init(|| self.ensure_private())
                .await?;
        }
        Ok(())
    }

    /// 用固定的网络错误文本避免暴露请求信息。
    fn network_error(&self, error: reqwest::Error) -> String {
        if error.is_timeout() {
            return "同步服务请求超时，请检查网络后重试。".into();
        }
        if error.is_connect() {
            return "无法连接同步服务，请检查服务地址和网络。".into();
        }
        "同步请求失败，请检查网络后重试。".into()
    }

    /// 生成 WebDAV 的 Basic 认证头，并将头值标记为敏感信息。
    fn webdav_authorization(&self) -> Result<HeaderValue, String> {
        let encoded = BASE64.encode(format!("{}:{}", self.config.username, self.secret));
        let mut value = HeaderValue::from_str(&format!("Basic {encoded}"))
            .map_err(|_| "WebDAV 用户名无效。".to_owned())?;
        value.set_sensitive(true);
        Ok(value)
    }

    /// 生成 GitHub Bearer 认证头，不接受会破坏请求头的令牌字符。
    fn github_authorization(&self) -> Result<HeaderValue, String> {
        let mut value = HeaderValue::from_str(&format!("Bearer {}", self.secret))
            .map_err(|_| "GitHub 访问令牌格式无效。".to_owned())?;
        value.set_sensitive(true);
        Ok(value)
    }

    /// 验证当前 GitHub 仓库为私有库，公开库或不明确状态一律拒绝。
    async fn ensure_private(&self) -> Result<(), String> {
        let url = github_repo_url(&self.base, &self.config.repo)?;
        let response = self.github_send(Method::GET, url, None).await?;
        let status = response.status();
        if !status.is_success() {
            return Err(github_status_error(status, true));
        }
        let body = read_body_limited(response, MAX_ERROR_EXCERPT).await?;
        let info: RepoInfo =
            serde_json::from_slice(&body).map_err(|_| "GitHub 仓库信息格式无效。".to_owned())?;
        if info.permissions.and_then(|access| access.push) == Some(false) {
            return Err("当前账号缺少 GitHub 仓库写入权限。".into());
        }
        if !info.private {
            return Err("同步仓库必须是 GitHub 私有库。".into());
        }
        Ok(())
    }

    /// 对测试文件执行创建冲突、错误版本、正确版本三种写入，避免服务端忽略条件头。
    async fn probe_conditional(&self, key: &str) -> Result<(), String> {
        let next = b"second".to_vec();
        expect_conflict(self.put(key, next.clone(), None).await)?;
        let (stored, tag) = self.get(key).await?.ok_or("同步服务未返回测试文件。")?;
        if stored != b"first" {
            return Err("同步服务返回了错误的内容。".into());
        }
        self.put(key, next.clone(), Some(&tag)).await?;
        expect_conflict(self.put(key, b"stale".to_vec(), Some(&tag)).await)?;
        let (updated, current) = self
            .get(key)
            .await?
            .ok_or("同步服务更新后丢失了测试文件。")?;
        if updated != next || current == tag {
            return Err("同步服务未正确更新版本。".into());
        }
        Ok(())
    }

    /// 构造 WebDAV 文件地址。
    fn webdav_file_url(&self, key: &str) -> Result<Url, String> {
        prefixed_url(&self.base, &self.path, Some(key))
    }

    /// 构造 WebDAV 集合地址，并保留集合路径末尾斜杠。
    fn webdav_dir_url(&self, count: usize) -> Result<Url, String> {
        prefixed_url(&self.base, &self.path[..count], None)
    }

    /// 逐级创建配置目录；405 表示集合已存在。
    async fn webdav_ensure_directories(&self) -> Result<(), String> {
        for count in 1..=self.path.len() {
            let url = self.webdav_dir_url(count)?;
            let response = self
                .webdav_send(
                    Method::from_bytes(b"MKCOL").expect("MKCOL 是有效的 HTTP 方法"),
                    url,
                    None,
                    None,
                    None,
                )
                .await?;
            let status = response.status();
            if status.is_success() || status == StatusCode::METHOD_NOT_ALLOWED {
                continue;
            }
            return Err(webdav_status_error(status, true));
        }
        Ok(())
    }

    /// 发送带最多五次同源或安全升级重定向的 WebDAV 请求。
    async fn webdav_send(
        &self,
        method: Method,
        url: Url,
        body: Option<&[u8]>,
        if_match: Option<&str>,
        if_none_match: Option<&str>,
    ) -> Result<Response, String> {
        let mut current = url;
        for hop in 0..=MAX_REDIRECTS {
            let mut request = self.client.request(method.clone(), current.clone());
            request = request.header(AUTHORIZATION, self.webdav_authorization()?);
            if let Some(bytes) = body {
                request = request
                    .header(CONTENT_TYPE, "application/octet-stream")
                    .body(bytes.to_vec());
            }
            if let Some(value) = if_match {
                request = request.header(header::IF_MATCH, value);
            }
            if let Some(value) = if_none_match {
                request = request.header(header::IF_NONE_MATCH, value);
            }
            let response = request
                .send()
                .await
                .map_err(|error| self.network_error(error))?;
            if !is_redirect(response.status()) {
                return Ok(response);
            }
            if hop == MAX_REDIRECTS {
                return Err("WebDAV 重定向次数过多。".into());
            }
            if response.status() == StatusCode::SEE_OTHER && method != Method::GET {
                return Err("WebDAV 对写入返回了不安全的 303 重定向。".into());
            }
            let target = redirect_target(&current, &response)?;
            ensure_same_origin_or_upgrade(&current, &target)?;
            current = target;
        }
        Err("WebDAV 重定向次数过多。".into())
    }

    /// 读取 WebDAV 文件并要求服务端返回可用于 If-Match 的强 ETag。
    async fn webdav_get_raw(&self, key: &str) -> Result<Option<(Vec<u8>, String)>, String> {
        let url = self.webdav_file_url(key)?;
        let mut retried_weak_etag = false;
        loop {
            let response = self
                .webdav_send(Method::GET, url.clone(), None, None, None)
                .await?;
            let status = response.status();
            if status == StatusCode::NOT_FOUND {
                return Ok(None);
            }
            if !status.is_success() {
                return Err(webdav_status_error(status, false));
            }
            if !retried_weak_etag && is_weak_etag(&response) {
                // Apache 在文件修改后 1 秒内返回弱 ETag，等待窗口结束后重试一次。
                retried_weak_etag = true;
                tokio::time::sleep(WEAK_ETAG_RETRY_DELAY).await;
                continue;
            }
            let etag = strong_etag(&response)?;
            let bytes = read_body_limited(response, MAX_FILE_BYTES - 1).await?;
            return Ok(Some((bytes, etag)));
        }
    }

    /// 以 If-None-Match 或 If-Match 发送 WebDAV 条件 PUT。
    async fn webdav_put_raw(
        &self,
        key: &str,
        bytes: Vec<u8>,
        expected: Option<&str>,
    ) -> Result<(), String> {
        if let Some(token) = expected {
            if !is_strong_etag(token) {
                return Err("同步版本标识无效。".into());
            }
        }
        let url = self.webdav_file_url(key)?;
        let (if_match, if_none_match) = match expected {
            Some(token) => (Some(token), None),
            None => (None, Some("*")),
        };
        let response = self
            .webdav_send(Method::PUT, url, Some(&bytes), if_match, if_none_match)
            .await?;
        let status = response.status();
        if status == StatusCode::PRECONDITION_FAILED {
            return Err("conflict".into());
        }
        if status.is_success() {
            return Ok(());
        }
        Err(webdav_status_error(status, true))
    }

    /// 清理探测文件；不存在也视为清理成功。
    async fn webdav_delete_raw(&self, key: &str) -> Result<(), String> {
        let url = self.webdav_file_url(key)?;
        let response = self
            .webdav_send(Method::DELETE, url, None, None, None)
            .await?;
        let status = response.status();
        if status.is_success() || status == StatusCode::NOT_FOUND {
            return Ok(());
        }
        Err(webdav_status_error(status, true))
    }

    /// 构造 S3 路径式对象地址。
    fn s3_object_url(&self, key: &str) -> Result<Url, String> {
        let mut segments = vec![self.config.bucket.clone()];
        segments.extend_from_slice(&self.path);
        prefixed_url(&self.base, &segments, Some(key))
    }

    /// 发送带 SigV4 签名且支持重新签名重定向的 S3 请求。
    async fn s3_send(
        &self,
        method: Method,
        url: Url,
        body: Option<&[u8]>,
        if_match: Option<&str>,
        if_none_match: Option<&str>,
    ) -> Result<Response, String> {
        let payload = body.unwrap_or(&[]);
        let mut current = url;
        let mut region = self.config.region.clone();
        for hop in 0..=MAX_REDIRECTS {
            let request = self
                .s3_signed_request(
                    &method,
                    &current,
                    &region,
                    payload,
                    body.is_some(),
                    if_match,
                    if_none_match,
                )
                .await?;
            let response = request
                .send()
                .await
                .map_err(|error| self.network_error(error))?;
            if !is_redirect(response.status()) {
                return Ok(response);
            }
            if hop == MAX_REDIRECTS {
                return Err("对象存储重定向次数过多。".into());
            }
            if response.status() == StatusCode::SEE_OTHER && method != Method::GET {
                return Err("对象存储对写入返回了不安全的 303 重定向。".into());
            }
            if let Some(value) = response.headers().get("x-amz-bucket-region") {
                let value = value
                    .to_str()
                    .map_err(|_| "对象存储返回了无效的区域重定向。".to_owned())?;
                if !valid_region(value) {
                    return Err("对象存储返回了无效的区域重定向。".into());
                }
                if value != region && response.headers().get("location").is_none() {
                    return Err(format!(
                        "请核对 S3 服务地址和区域，存储桶所在区域为 {value}。"
                    ));
                }
                region = value.to_owned();
            }
            let target = redirect_target(&current, &response)?;
            if target.host_str() != current.host_str() {
                return Err("S3 返回了其他主机的地址，请填写存储桶所在区域的服务地址。".into());
            }
            ensure_same_origin_or_upgrade(&current, &target)?;
            current = target;
        }
        Err("对象存储重定向次数过多。".into())
    }

    /// 为单个 S3 请求计算载荷哈希、规范请求和 SigV4 授权头。
    #[allow(clippy::too_many_arguments)]
    async fn s3_signed_request(
        &self,
        method: &Method,
        url: &Url,
        region: &str,
        payload: &[u8],
        send_body: bool,
        if_match: Option<&str>,
        if_none_match: Option<&str>,
    ) -> Result<reqwest::RequestBuilder, String> {
        let host = canonical_host(url)?;
        let now = OffsetDateTime::now_utc().to_offset(UtcOffset::UTC);
        let amz_date = now
            .format(AMZ_TIME_FORMAT)
            .map_err(|_| "无法生成对象存储请求时间。".to_owned())?;
        let date = &amz_date[..8];
        let payload_hash = sha256_hex(payload);
        let mut canonical_headers = vec![
            ("host", host.clone()),
            ("x-amz-content-sha256", payload_hash.clone()),
            ("x-amz-date", amz_date.clone()),
        ];
        if let Some(value) = if_match {
            canonical_headers.push(("if-match", value.to_owned()));
        }
        if let Some(value) = if_none_match {
            canonical_headers.push(("if-none-match", value.to_owned()));
        }
        if !self.config.user_agent.is_empty() {
            canonical_headers.push(("user-agent", self.config.user_agent.clone()));
        }
        canonical_headers.sort_by(|left, right| left.0.cmp(right.0));
        let mut canonical_headers_text = String::new();
        for (name, value) in &canonical_headers {
            canonical_headers_text.push_str(name);
            canonical_headers_text.push(':');
            canonical_headers_text.push_str(value.trim());
            canonical_headers_text.push('\n');
        }
        let signed_headers = canonical_headers
            .iter()
            .map(|(name, _)| *name)
            .collect::<Vec<_>>()
            .join(";");
        let canonical_request = format!(
            "{}\n{}\n{}\n{}\n{}\n{}",
            method.as_str(),
            url.path(),
            canonical_query(url),
            canonical_headers_text,
            signed_headers,
            payload_hash
        );
        let scope = format!("{date}/{region}/s3/aws4_request");
        let string_to_sign = format!(
            "AWS4-HMAC-SHA256\n{amz_date}\n{scope}\n{}",
            sha256_hex(canonical_request.as_bytes())
        );
        let date_key = hmac_sha256(format!("AWS4{}", self.secret).as_bytes(), date.as_bytes());
        let region_key = hmac_sha256(&date_key, region.as_bytes());
        let service_key = hmac_sha256(&region_key, b"s3");
        let signing_key = hmac_sha256(&service_key, b"aws4_request");
        let signature = hex_encode(&hmac_sha256(&signing_key, string_to_sign.as_bytes()));
        let authorization = format!(
            "AWS4-HMAC-SHA256 Credential={}/{}, SignedHeaders={}, Signature={}",
            self.config.username, scope, signed_headers, signature
        );
        let mut authorization_value = HeaderValue::from_str(&authorization)
            .map_err(|_| "S3 Access Key ID 格式无效。".to_owned())?;
        authorization_value.set_sensitive(true);
        let mut request = self
            .client
            .request(method.clone(), url.clone())
            .header(AUTHORIZATION, authorization_value);
        for (name, value) in &canonical_headers {
            let header_name = HeaderName::from_bytes(name.as_bytes())
                .map_err(|_| "无法生成对象存储请求头。".to_owned())?;
            let header_value =
                HeaderValue::from_str(value).map_err(|_| "对象存储条件写令牌无效。".to_owned())?;
            if header_name == USER_AGENT {
                // 替换而非追加，避免默认客户端标识同时发送，导致服务端不认可绑定的客户端。
                let mut headers = reqwest::header::HeaderMap::new();
                headers.insert(header_name, header_value);
                request = request.headers(headers);
            } else {
                request = request.header(header_name, header_value);
            }
        }
        if send_body {
            request = request
                .header(CONTENT_TYPE, "application/octet-stream")
                .body(payload.to_vec());
        }
        Ok(request)
    }

    /// 读取 S3 对象并要求响应提供非弱 ETag。
    async fn s3_get_raw(&self, key: &str) -> Result<Option<(Vec<u8>, String)>, String> {
        let url = self.s3_object_url(key)?;
        let response = self.s3_send(Method::GET, url, None, None, None).await?;
        let status = response.status();
        if status == StatusCode::NOT_FOUND {
            return Ok(None);
        }
        if !status.is_success() {
            return Err(s3_status_error(status, false));
        }
        let etag = strong_etag(&response)?;
        let bytes = read_body_limited(response, MAX_FILE_BYTES - 1).await?;
        Ok(Some((bytes, etag)))
    }

    /// 以 If-None-Match 或 If-Match 发送 S3 条件 PUT。
    async fn s3_put_raw(
        &self,
        key: &str,
        bytes: Vec<u8>,
        expected: Option<&str>,
    ) -> Result<(), String> {
        if let Some(token) = expected {
            if !is_strong_etag(token) {
                return Err("同步版本标识无效。".into());
            }
        }
        let url = self.s3_object_url(key)?;
        let (if_match, if_none_match) = match expected {
            Some(token) => (Some(token), None),
            None => (None, Some("*")),
        };
        let response = self
            .s3_send(Method::PUT, url, Some(&bytes), if_match, if_none_match)
            .await?;
        let status = response.status();
        if status == StatusCode::PRECONDITION_FAILED || status == StatusCode::CONFLICT {
            return Err("conflict".into());
        }
        if status.is_success() {
            return Ok(());
        }
        Err(s3_status_error(status, true))
    }

    /// 删除探测对象；不存在也视为清理成功。
    async fn s3_delete_raw(&self, key: &str) -> Result<(), String> {
        let url = self.s3_object_url(key)?;
        let response = self.s3_send(Method::DELETE, url, None, None, None).await?;
        let status = response.status();
        if status.is_success() || status == StatusCode::NOT_FOUND {
            return Ok(());
        }
        Err(s3_status_error(status, true))
    }

    /// 构造 GitHub Contents 文件地址，并在配置分支时附加 ref 参数。
    fn github_contents_url(&self, key: &str) -> Result<Url, String> {
        let (owner, repo) = split_repo(&self.config.repo)?;
        let mut raw = self.base.as_str().trim_end_matches('/').to_owned();
        raw.push_str("/repos/");
        raw.push_str(&encode_component(owner));
        raw.push('/');
        raw.push_str(&encode_component(repo));
        raw.push_str("/contents");
        for segment in &self.path {
            raw.push('/');
            raw.push_str(&encode_component(segment));
        }
        raw.push('/');
        raw.push_str(&encode_component(key));
        let mut url = Url::parse(&raw).map_err(|_| "无法生成 GitHub 文件地址。".to_owned())?;
        if !self.config.branch.trim().is_empty() {
            url.query_pairs_mut()
                .append_pair("ref", self.config.branch.trim());
        }
        Ok(url)
    }

    /// 发送带鉴权和同源重定向保护的 GitHub 请求。
    async fn github_send(
        &self,
        method: Method,
        url: Url,
        body: Option<&[u8]>,
    ) -> Result<Response, String> {
        let mut current = url;
        for hop in 0..=MAX_REDIRECTS {
            let mut request = self
                .client
                .request(method.clone(), current.clone())
                .header(AUTHORIZATION, self.github_authorization()?)
                .header(ACCEPT, "application/vnd.github+json")
                .header(USER_AGENT, "beidanci-sync")
                .header("x-github-api-version", "2022-11-28");
            if let Some(bytes) = body {
                request = request
                    .header(CONTENT_TYPE, "application/json")
                    .body(bytes.to_vec());
            }
            let response = request
                .send()
                .await
                .map_err(|error| self.network_error(error))?;
            if !is_redirect(response.status()) {
                return Ok(response);
            }
            if hop == MAX_REDIRECTS {
                return Err("GitHub 重定向次数过多。".into());
            }
            if response.status() == StatusCode::SEE_OTHER && method != Method::GET {
                return Err("GitHub 对写入返回了不安全的 303 重定向。".into());
            }
            let target = redirect_target(&current, &response)?;
            ensure_same_origin_or_upgrade(&current, &target)?;
            current = target;
        }
        Err("GitHub 重定向次数过多。".into())
    }

    /// 解码 GitHub Contents 文件，并验证大小和 SHA。
    async fn github_get_raw(&self, key: &str) -> Result<Option<(Vec<u8>, String)>, String> {
        let url = self.github_contents_url(key)?;
        let response = self.github_send(Method::GET, url, None).await?;
        let status = response.status();
        if status == StatusCode::NOT_FOUND {
            return Ok(None);
        }
        if !status.is_success() {
            return Err(github_status_error(status, false));
        }
        let body = read_body_limited(response, MAX_GITHUB_RESPONSE).await?;
        let info: ContentInfo =
            serde_json::from_slice(&body).map_err(|_| "GitHub 文件响应格式无效。".to_owned())?;
        if info.kind.as_deref().is_some_and(|kind| kind != "file") {
            return Err("GitHub 同步路径不是普通文件。".into());
        }
        if info.size.is_some_and(|size| size >= MAX_FILE_BYTES as u64) {
            return Err("GitHub 同步文件超过大小限制。".into());
        }
        if info.encoding.as_deref() != Some("base64") {
            return Err("GitHub 未内联返回同步文件内容。".into());
        }
        let sha = info
            .sha
            .filter(|value| valid_version_token(value))
            .ok_or_else(|| "GitHub 文件缺少有效 SHA。".to_owned())?;
        let encoded = info
            .content
            .ok_or_else(|| "GitHub 未返回同步文件内容。".to_owned())?;
        let compact: Vec<u8> = encoded
            .bytes()
            .filter(|byte| !byte.is_ascii_whitespace())
            .collect();
        let bytes = BASE64
            .decode(compact)
            .map_err(|_| "GitHub 文件内容解码失败。".to_owned())?;
        validate_file_size(bytes.len())?;
        Ok(Some((bytes, sha)))
    }

    /// 通过 Contents API 写入文件，传递 SHA 或依赖服务端拒绝无条件覆盖。
    async fn github_put_raw(
        &self,
        key: &str,
        bytes: Vec<u8>,
        expected: Option<&str>,
    ) -> Result<(), String> {
        if let Some(token) = expected {
            if !valid_version_token(token) {
                return Err("同步版本标识无效。".into());
            }
        }
        let url = self.github_contents_url(key)?;
        let mut payload = Map::new();
        payload.insert(
            "message".into(),
            Value::String(format!("sync: write {key}")),
        );
        payload.insert("content".into(), Value::String(BASE64.encode(&bytes)));
        if !self.config.branch.trim().is_empty() {
            payload.insert(
                "branch".into(),
                Value::String(self.config.branch.trim().to_owned()),
            );
        }
        if let Some(sha) = expected {
            payload.insert("sha".into(), Value::String(sha.to_owned()));
        }
        let body = serde_json::to_vec(&Value::Object(payload))
            .map_err(|_| "无法生成 GitHub 写入请求。".to_owned())?;
        let response = self.github_send(Method::PUT, url, Some(&body)).await?;
        let status = response.status();
        if status == StatusCode::CONFLICT || status == StatusCode::PRECONDITION_FAILED {
            return Err("conflict".into());
        }
        if status.is_success() {
            return Ok(());
        }
        if status == StatusCode::UNPROCESSABLE_ENTITY {
            let excerpt = read_error_excerpt(response).await;
            let lower = excerpt.to_ascii_lowercase();
            let mentions_conflict = lower.contains("sha")
                && (lower.contains("wasn't supplied")
                    || lower.contains("was not supplied")
                    || lower.contains("does not match")
                    || lower.contains("doesn't match")
                    || lower.contains("conflict"));
            if mentions_conflict {
                return Err("conflict".into());
            }
            // 部分 GitHub 兼容服务不返回消息正文，再以当前 SHA 判断是否为条件冲突。
            return match self.github_get_raw(key).await {
                Ok(Some((_, current)))
                    if expected.is_none() || Some(current.as_str()) != expected =>
                {
                    Err("conflict".into())
                }
                Ok(None) if expected.is_some() => Err("conflict".into()),
                _ => Err(github_status_error(status, true)),
            };
        }
        Err(github_status_error(status, true))
    }
}

/// 解析协议类型，未知值立即拒绝。
fn parse_kind(value: &str) -> Result<Kind, String> {
    match value.trim().to_ascii_lowercase().as_str() {
        "webdav" => Ok(Kind::WebDav),
        "s3" => Ok(Kind::S3),
        "github" => Ok(Kind::GitHub),
        _ => Err("不支持的同步服务类型。".into()),
    }
}

/// 规范化同步目录，空缺时回退到默认 beidanci。
fn normalize_path(value: &str) -> Result<Vec<String>, String> {
    let source = if value.trim().is_empty() {
        DEFAULT_PATH
    } else {
        value.trim()
    };
    if source.contains('\\') {
        return Err("同步目录格式无效。".into());
    }
    let mut parts = Vec::new();
    let mut total = 0usize;
    for part in source.split('/') {
        if part.is_empty() {
            continue;
        }
        if part == "."
            || part == ".."
            || part.len() > 255
            || part.chars().any(|character| character.is_control())
        {
            return Err("同步目录格式无效。".into());
        }
        total += part.len() + 1;
        if total > 2048 {
            return Err("同步目录过长。".into());
        }
        parts.push(part.to_owned());
    }
    if parts.is_empty() {
        parts.push(DEFAULT_PATH.to_owned());
    }
    Ok(parts)
}

/// 解析并规范化服务基地址；GitHub 未填写地址时使用官方 API。
fn normalize_endpoint(kind: Kind, config: &Config) -> Result<Url, String> {
    let trimmed = config.endpoint.trim();
    let raw = if trimmed.is_empty() {
        match kind {
            Kind::GitHub => GITHUB_API.to_owned(),
            Kind::S3 => format!("https://s3.{}.amazonaws.com", config.region.trim()),
            Kind::WebDav => return Err("请填写 WebDAV 服务地址。".into()),
        }
    } else {
        trimmed.to_owned()
    };
    let url = Url::parse(&raw).map_err(|_| "同步服务地址格式无效。".to_owned())?;
    if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() {
        return Err("同步服务地址仅支持 HTTP 或 HTTPS。".into());
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err("同步服务地址不能包含内嵌用户名或密码。".into());
    }
    if url.query().is_some() || url.fragment().is_some() {
        return Err("同步服务地址不能包含查询参数或片段。".into());
    }
    if kind == Kind::S3 && url.path() != "/" && !url.path().is_empty() {
        return Err("S3 路径式地址必须填写服务根地址。".into());
    }
    let normalized = format!("{}/", url.as_str().trim_end_matches('/'));
    Url::parse(&normalized).map_err(|_| "同步服务地址格式无效。".to_owned())
}

/// 按协议检查必填字段和可安全放入请求的内容。
fn validate_protocol_fields(kind: Kind, config: &Config, secret: &str) -> Result<(), String> {
    match kind {
        Kind::WebDav => {
            if config.username.is_empty()
                || config.username.contains(':')
                || config.username.chars().any(char::is_control)
            {
                return Err("WebDAV 用户名格式无效。".into());
            }
        }
        Kind::S3 => {
            if config.username.is_empty()
                || !config.username.bytes().all(|byte| byte.is_ascii_graphic())
                || config.username.chars().any(char::is_whitespace)
            {
                return Err("S3 Access Key ID 格式无效。".into());
            }
            if !valid_region(config.region.trim()) {
                return Err("S3 区域格式无效。".into());
            }
            if !valid_bucket(config.bucket.trim()) {
                return Err("S3 存储桶名称格式无效。".into());
            }
            if secret.len() > 1024 {
                return Err("S3 Secret Access Key 格式无效。".into());
            }
        }
        Kind::GitHub => {
            split_repo(&config.repo)?;
            let branch = config.branch.trim();
            if branch.len() > 255
                || branch
                    .chars()
                    .any(|character| character.is_control() || character.is_whitespace())
            {
                return Err("GitHub 分支名称格式无效。".into());
            }
            HeaderValue::from_str(&format!("Bearer {secret}"))
                .map_err(|_| "GitHub 访问令牌格式无效。".to_owned())?;
        }
    }
    Ok(())
}

/// 校验扁平 ASCII 文件名，阻止路径穿越和控制字符。
fn validate_key(key: &str) -> Result<(), String> {
    if key.is_empty()
        || key.len() > 128
        || key == "."
        || key == ".."
        || !key
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
    {
        return Err("同步文件名格式无效。".into());
    }
    Ok(())
}

/// 文件必须严格小于 700 KiB，达到上限也拒绝。
fn validate_file_size(size: usize) -> Result<(), String> {
    if size >= MAX_FILE_BYTES {
        return Err("单个同步文件必须小于 700 KiB。".into());
    }
    Ok(())
}

/// 校验 S3 区域标识，兼容 auto 及常见区域名称。
fn valid_region(region: &str) -> bool {
    !region.is_empty()
        && region.len() <= 64
        && region
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
}

/// 校验标准 S3 存储桶名称。
fn valid_bucket(bucket: &str) -> bool {
    let length = bucket.len();
    (3..=63).contains(&length)
        && bucket.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'.' | b'-')
        })
        && bucket
            .bytes()
            .next()
            .is_some_and(|byte| byte.is_ascii_alphanumeric())
        && bucket
            .bytes()
            .last()
            .is_some_and(|byte| byte.is_ascii_alphanumeric())
        && !bucket.contains("..")
}

/// 拆分并校验 GitHub owner/repo 两段标识。
fn split_repo(repo: &str) -> Result<(&str, &str), String> {
    let mut parts = repo.trim().split('/');
    let owner = parts.next().unwrap_or_default();
    let name = parts.next().unwrap_or_default();
    if owner.is_empty()
        || name.is_empty()
        || parts.next().is_some()
        || !owner
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        || !name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
    {
        return Err("GitHub 仓库格式应为 owner/repo。".into());
    }
    Ok((owner, name))
}

/// 将路径各段按安全字符编码后拼接到服务基地址。
fn prefixed_url(base: &Url, segments: &[String], key: Option<&str>) -> Result<Url, String> {
    let mut raw = base.as_str().trim_end_matches('/').to_owned();
    for segment in segments {
        raw.push('/');
        raw.push_str(&encode_component(segment));
    }
    if let Some(file) = key {
        raw.push('/');
        raw.push_str(&encode_component(file));
    } else {
        raw.push('/');
    }
    Url::parse(&raw).map_err(|_| "无法生成同步文件地址。".to_owned())
}

/// 对单个路径分量执行 RFC 3986 百分号编码。
fn encode_component(value: &str) -> String {
    utf8_percent_encode(value, COMPONENT_ENCODE_SET).to_string()
}

/// 构造 GitHub 仓库元数据地址。
fn github_repo_url(base: &Url, repo: &str) -> Result<Url, String> {
    let (owner, name) = split_repo(repo)?;
    let raw = format!(
        "{}/repos/{}/{}",
        base.as_str().trim_end_matches('/'),
        encode_component(owner),
        encode_component(name)
    );
    Url::parse(&raw).map_err(|_| "无法生成 GitHub 仓库地址。".to_owned())
}

/// 判断 HTTP 状态是否属于需要手动处理的重定向。
fn is_redirect(status: StatusCode) -> bool {
    matches!(
        status,
        StatusCode::MOVED_PERMANENTLY
            | StatusCode::FOUND
            | StatusCode::SEE_OTHER
            | StatusCode::TEMPORARY_REDIRECT
            | StatusCode::PERMANENT_REDIRECT
    )
}

/// 从响应 Location 解析下一跳，并拒绝携带内嵌凭据或片段的目标。
fn redirect_target(current: &Url, response: &Response) -> Result<Url, String> {
    let location = response
        .headers()
        .get(LOCATION)
        .and_then(|value| value.to_str().ok())
        .ok_or_else(|| "同步服务返回了无效的重定向。".to_owned())?;
    let target = current
        .join(location)
        .map_err(|_| "同步服务返回了无效的重定向。".to_owned())?;
    if !matches!(target.scheme(), "http" | "https")
        || target.host_str().is_none()
        || !target.username().is_empty()
        || target.password().is_some()
        || target.fragment().is_some()
    {
        return Err("同步服务返回了不安全的重定向。".into());
    }
    Ok(target)
}

/// 仅允许同源跳转，或同一主机从 HTTP 升级到 HTTPS。
fn ensure_same_origin_or_upgrade(from: &Url, to: &Url) -> Result<(), String> {
    let same_host = from.host_str() == to.host_str();
    if !same_host {
        return Err("同步服务返回了跨域重定向，已拒绝发送凭据。".into());
    }
    let safe = match (from.scheme(), to.scheme()) {
        ("https", "https") | ("http", "http") => {
            from.port_or_known_default() == to.port_or_known_default()
        }
        ("http", "https") => from.port().is_none() && to.port().is_none(),
        _ => false,
    };
    if safe {
        Ok(())
    } else {
        Err("同步服务返回了降级或跨端口重定向。".into())
    }
}

/// 生成不含默认端口、可直接用于 SigV4 的主机头。
fn canonical_host(url: &Url) -> Result<String, String> {
    let host = url
        .host_str()
        .ok_or_else(|| "对象存储地址缺少主机。".to_owned())?;
    Ok(match url.port() {
        Some(port) => format!("{host}:{port}"),
        None => host.to_owned(),
    })
}

/// 将查询参数按 SigV4 要求编码并排序。
fn canonical_query(url: &Url) -> String {
    let mut pairs: Vec<(String, String)> = url
        .query_pairs()
        .map(|(key, value)| (encode_component(&key), encode_component(&value)))
        .collect();
    pairs.sort();
    pairs
        .into_iter()
        .map(|(key, value)| format!("{key}={value}"))
        .collect::<Vec<_>>()
        .join("&")
}

/// 计算 SHA-256 的小写十六进制摘要。
fn sha256_hex(bytes: &[u8]) -> String {
    hex_encode(&Sha256::digest(bytes))
}

/// 使用 HMAC-SHA256 生成固定长度密钥或签名。
fn hmac_sha256(key: &[u8], data: &[u8]) -> [u8; 32] {
    let mut mac = Hmac::<Sha256>::new_from_slice(key).expect("HMAC accepts any key length");
    mac.update(data);
    let bytes = mac.finalize().into_bytes();
    let mut output = [0u8; 32];
    output.copy_from_slice(&bytes);
    output
}

/// 将字节数组编码为小写十六进制字符串。
fn hex_encode(bytes: &[u8]) -> String {
    let mut output = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut output, "{byte:02x}");
    }
    output
}

/// 从响应提取并校验强 ETag，弱 ETag 或缺失都拒绝。
fn strong_etag(response: &Response) -> Result<String, String> {
    let value = response
        .headers()
        .get(ETAG)
        .and_then(|value| value.to_str().ok())
        .ok_or_else(|| "同步服务未提供强 ETag，无法安全条件写入。".to_owned())?;
    if !is_strong_etag(value) {
        return Err("同步服务只返回了弱 ETag 或无效 ETag，无法安全条件写入。".into());
    }
    Ok(value.to_owned())
}

/// 判断响应是否明确返回弱 ETag；缺失或非法值仍由强 ETag 校验拒绝。
fn is_weak_etag(response: &Response) -> bool {
    response
        .headers()
        .get(ETAG)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.starts_with("W/"))
}

/// 只接受带双引号的强 ETag，避免条件头解释为多个版本。
fn is_strong_etag(value: &str) -> bool {
    value.len() >= 2
        && value.starts_with('"')
        && value.ends_with('"')
        && value[1..value.len() - 1]
            .bytes()
            .all(|byte| byte.is_ascii_graphic() && byte != b'"')
}

/// GitHub SHA 或调用方版本令牌只接受有限可见 ASCII，避免头与 JSON 注入。
fn valid_version_token(value: &str) -> bool {
    !value.is_empty() && value.len() <= 128 && value.bytes().all(|byte| byte.is_ascii_graphic())
}

/// 条件写探测必须得到精确的 conflict，否则一律视为不支持。
fn expect_conflict(result: Result<(), String>) -> Result<(), String> {
    match result {
        Err(error) if error == "conflict" => Ok(()),
        Ok(()) => Err("同步服务未执行条件写入，已拒绝启用同步。".into()),
        Err(error) => Err(error),
    }
}

/// 读取响应体并执行包含上限的最大字节限制。
async fn read_body_limited(mut response: Response, maximum: usize) -> Result<Vec<u8>, String> {
    if response
        .content_length()
        .is_some_and(|length| length > maximum as u64)
    {
        return Err("同步服务响应体过大。".into());
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| "读取同步服务响应失败。".to_owned())?
    {
        if bytes.len().saturating_add(chunk.len()) > maximum {
            return Err("同步服务响应体过大。".into());
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

/// 丢弃错误响应，仅读取有限正文用于内部冲突判定，绝不透传原文。
async fn read_error_excerpt(mut response: Response) -> String {
    let mut bytes = Vec::new();
    while bytes.len() < MAX_ERROR_EXCERPT {
        match response.chunk().await {
            Ok(Some(chunk)) => bytes.extend_from_slice(&chunk),
            _ => break,
        }
    }
    bytes.truncate(MAX_ERROR_EXCERPT);
    String::from_utf8_lossy(&bytes).into_owned()
}

/// WebDAV 错误状态统一转成脱敏文本。
fn webdav_status_error(status: StatusCode, writing: bool) -> String {
    match status {
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => {
            "WebDAV 鉴权失败或没有所需权限。".into()
        }
        StatusCode::NOT_FOUND => "WebDAV 目录不存在。".into(),
        StatusCode::CONFLICT if writing => "WebDAV 目录状态冲突。".into(),
        _ => format!("WebDAV 请求失败（HTTP {}）。", status.as_u16()),
    }
}

/// S3 错误状态统一转成脱敏文本。
fn s3_status_error(status: StatusCode, writing: bool) -> String {
    match status {
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => {
            "对象存储鉴权失败或没有所需权限。".into()
        }
        StatusCode::NOT_FOUND => "对象存储存储桶或文件不存在。".into(),
        StatusCode::BAD_REQUEST if writing => "对象存储拒绝了写入请求。".into(),
        _ => format!("对象存储请求失败（HTTP {}）。", status.as_u16()),
    }
}

/// GitHub 错误状态统一转成脱敏文本。
fn github_status_error(status: StatusCode, repository_level: bool) -> String {
    match status {
        StatusCode::UNAUTHORIZED => "GitHub 访问令牌无效或已过期。".into(),
        StatusCode::FORBIDDEN => "GitHub 访问被拒绝，请检查令牌权限或限流状态。".into(),
        StatusCode::NOT_FOUND if repository_level => {
            "无法访问 GitHub 仓库，请检查私有仓库地址和令牌权限。".into()
        }
        StatusCode::NOT_FOUND => "GitHub 仓库或分支不存在。".into(),
        StatusCode::TOO_MANY_REQUESTS => "GitHub 请求过于频繁，请稍后重试。".into(),
        _ => format!("GitHub 请求失败（HTTP {}）。", status.as_u16()),
    }
}

#[cfg(test)]
pub(super) mod tests;
