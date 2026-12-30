use std::{
    future::{poll_fn, Future},
    sync::LazyLock,
    task::Poll,
    time::Duration,
};

use reqwest::{header, Client, RequestBuilder, Response, Url};
use serde::{Deserialize, Serialize};

use super::settings::{valid_voice, validate_key};

/// OpenAI 兼容服务所需的模型字段。
const MODEL: &str = "tts-1";

/// 每次调用的总超时包含读取响应体。
const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);

/// 避免服务返回超大内容占满内存或缓存。
const MAX_AUDIO_BYTES: usize = 2 * 1024 * 1024;

/// 英语音色清单的最大响应大小。
const MAX_VOICE_BYTES: usize = 512 * 1024;

/// 共享连接并禁止重定向，Bearer 只发给用户配置的端点。
static CLIENT: LazyLock<Result<Client, reqwest::Error>> = LazyLock::new(|| {
    Client::builder()
        .connect_timeout(Duration::from_secs(4))
        .timeout(REQUEST_TIMEOUT)
        .redirect(reqwest::redirect::Policy::none())
        // 重试由学习页按当前请求和配置版本调度。
        .retry(reqwest::retry::never())
        .no_proxy()
        .build()
});

/// 在分派锁内启动请求，后续轮询只等待已启动的传输。
pub(super) async fn start_guarded<T, G>(
    request: impl Future<Output = Result<T, String>>,
    guard: impl FnOnce() -> Result<G, String>,
) -> Result<T, String> {
    let mut request = std::pin::pin!(request);
    let mut guard = Some(guard);
    poll_fn(|context| {
        let Some(guard) = guard.take() else {
            return request.as_mut().poll(context);
        };
        let _dispatch = match guard() {
            Ok(guard) => guard,
            Err(error) => return Poll::Ready(Err(error)),
        };
        request.as_mut().poll(context)
    })
    .await
}

/// Edge TTS 的 OpenAI 兼容合成请求体。
#[derive(Serialize)]
struct Synthesis<'a> {
    /// 服务要求的模型标识。
    model: &'static str,
    /// 待发音的学习文本。
    input: &'a str,
    /// 服务识别的音色 ID。
    voice: &'a str,
    /// Tauri 前端和本地缓存共同使用 MP3。
    response_format: &'static str,
    /// 服务端朗读语速倍数。
    speed: f64,
}

/// 音色列表的兼容响应结构。
#[derive(Deserialize)]
struct VoiceList {
    /// 服务声明可用的音色。
    voices: Vec<Voice>,
}

/// 音色选项只使用稳定的服务 ID。
#[derive(Deserialize)]
struct Voice {
    /// Edge 音色的 ShortName。
    id: String,
}

/// 429 响应的错误格式，学习页合成需要机器可读的重试时间。
#[derive(Clone, Copy)]
enum ThrottleStyle {
    /// 试听和音色列表保留原有面向用户的提示。
    Human,
    /// 学习页合成同时返回重试时间。
    Detailed,
}

impl ThrottleStyle {
    /// 秒数直接传递，HTTP 日期由前端按本机时钟换算。
    fn error(self, response: &Response) -> String {
        if matches!(self, Self::Human) {
            return "语音服务请求过多，请稍后重试。".into();
        }
        let retry_after = response
            .headers()
            .get(header::RETRY_AFTER)
            .and_then(|value| value.to_str().ok())
            .map(str::trim)
            .filter(|value| value.parse::<u64>().is_ok() || value.ends_with(" GMT"))
            .unwrap_or("1");
        format!("429:{retry_after}:语音服务请求过多，请稍后重试。")
    }
}

/// 获取连接池，将客户端初始化失败转成简洁的中文提示。
fn client() -> Result<&'static Client, String> {
    CLIENT
        .as_ref()
        .map_err(|_| "无法初始化语音网络连接。".into())
}

/// 对选定目标设置敏感请求头，避免调试格式输出密钥。
fn authorize(request: RequestBuilder, key: Option<&str>) -> Result<RequestBuilder, String> {
    if let Some(key) = key {
        validate_key(key)?;
        let mut value = header::HeaderValue::from_str(&format!("Bearer {key}"))
            .map_err(|_| "无法使用当前语音密钥。")?;
        value.set_sensitive(true);
        return Ok(request.header(header::AUTHORIZATION, value));
    }
    Ok(request)
}

/// 统一处理请求失败，省略服务原始错误与响应体。
fn network_error(error: reqwest::Error) -> String {
    if error.is_timeout() {
        "语音服务请求超时，请检查局域网连接后重试。".into()
    } else {
        "无法连接语音服务，请检查服务地址和网络。".into()
    }
}

/// 检查 HTTP 状态并限制响应体大小。
async fn response_body(
    mut response: Response,
    limit: usize,
    throttle: ThrottleStyle,
) -> Result<Vec<u8>, String> {
    let status = response.status();
    if !status.is_success() {
        return Err(match status.as_u16() {
            401 | 403 => "语音服务拒绝鉴权，请检查密钥。".into(),
            404 => "语音服务没有提供此接口，请检查服务地址。".into(),
            429 => throttle.error(&response),
            _ if status.is_redirection() => "语音服务返回重定向，请直接填写最终服务地址。".into(),
            _ => format!("语音服务请求失败（HTTP {}）。", status.as_u16()),
        });
    }
    if response
        .content_length()
        .is_some_and(|length| length > limit as u64)
    {
        return Err("语音服务响应过大。".into());
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(network_error)? {
        if bytes.len() + chunk.len() > limit {
            return Err("语音服务响应过大。".into());
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

/// 识别 ID3 标头或 MP3 帧同步字，避免把服务错误页写入缓存。
pub(super) fn looks_like_mp3(bytes: &[u8]) -> bool {
    (bytes.len() >= 10 && bytes.starts_with(b"ID3"))
        || (bytes.len() >= 4 && bytes[0] == 0xff && bytes[1] & 0xe6 == 0xe2)
}

/// 发送合成请求，并按调用场景格式化限流错误。
async fn synthesize_with_throttle(
    endpoint: Url,
    key: Option<&str>,
    input: &str,
    voice: &str,
    speed: f64,
    throttle: ThrottleStyle,
) -> Result<Vec<u8>, String> {
    let request = client()?.post(endpoint).json(&Synthesis {
        model: MODEL,
        input,
        voice,
        response_format: "mp3",
        speed,
    });
    let response = authorize(request, key)?
        .send()
        .await
        .map_err(network_error)?;
    let bytes = response_body(response, MAX_AUDIO_BYTES, throttle).await?;
    if !looks_like_mp3(&bytes) {
        return Err("语音服务未返回有效的 MP3 音频。".into());
    }
    Ok(bytes)
}

/// 请求学习页 MP3 音频，429 时返回带重试时间的错误。
pub(super) async fn synthesize(
    endpoint: Url,
    key: Option<&str>,
    input: &str,
    voice: &str,
    speed: f64,
) -> Result<Vec<u8>, String> {
    synthesize_with_throttle(endpoint, key, input, voice, speed, ThrottleStyle::Detailed).await
}

/// 请求试听 MP3 音频，429 时保持面向用户的中文提示。
pub(super) async fn synthesize_preview(
    endpoint: Url,
    key: Option<&str>,
    input: &str,
    voice: &str,
    speed: f64,
) -> Result<Vec<u8>, String> {
    synthesize_with_throttle(endpoint, key, input, voice, speed, ThrottleStyle::Human).await
}

/// 从合成接口的版本路径推导同源音色接口。
pub(super) async fn list_voices(
    mut endpoint: Url,
    key: Option<&str>,
) -> Result<Vec<String>, String> {
    let path = endpoint.path().trim_end_matches("/audio/speech").to_owned();
    endpoint.set_path(&format!("{path}/voices"));
    let request = client()?.get(endpoint).query(&[("language", "en")]);
    let response = authorize(request, key)?
        .send()
        .await
        .map_err(network_error)?;
    let bytes = response_body(response, MAX_VOICE_BYTES, ThrottleStyle::Human).await?;
    parse_voices(&bytes)
}

/// 只保留有效的英语音色，避免重复选项和非音色内容。
pub(super) fn parse_voices(bytes: &[u8]) -> Result<Vec<String>, String> {
    let result: VoiceList =
        serde_json::from_slice(bytes).map_err(|_| "语音服务返回的音色列表格式有误。")?;
    let mut choices: Vec<_> = result
        .voices
        .into_iter()
        .map(|voice| voice.id)
        .filter(|id| valid_voice(id))
        .collect();
    choices.sort_unstable();
    choices.dedup();
    Ok(choices)
}
