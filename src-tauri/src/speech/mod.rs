mod settings;
mod transport;

use std::sync::MutexGuard;

use reqwest::Url;
use rusqlite::{params, Connection, OptionalExtension};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use tauri::{ipc::Response, State};

use crate::Database;
use settings::{normalize_endpoint, read_key, DATABASE_ERROR};
pub use settings::{Draft, SettingsView};

/// 试听使用固定例句，并应用表单里的例句语速。
const SAMPLE: &str = "Practice makes progress.";

/// 单次合成的文本长度上限，足够覆盖学习例句。
const MAX_CHARACTERS: usize = 2_000;

/// 只保留近期写入的有限条语音，控制本地缓存占用。
const CACHE_ENTRIES: u32 = 64;

/// 没有地址时引导用户配置服务。
const MISSING_ENDPOINT: &str = "请先在语音设置中填写 Edge TTS 服务地址。";

/// 学习页面发音场景，分别读取设置中的速度与自动播放选项。
#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// 单词或短语。
    Word,
    /// 学习例句。
    Sentence,
}

impl Kind {
    /// 根据启用状态和发音场景确定请求语速，静默跳过时返回空值。
    fn speed(
        &self,
        preferences: &settings::Preferences,
        automatic: bool,
    ) -> Result<Option<f64>, String> {
        let (autoplay, speed) = match self {
            Self::Word => (preferences.auto_word, preferences.word_speed),
            Self::Sentence => (preferences.auto_sentence, preferences.sentence_speed),
        };
        if automatic && !(preferences.enabled && autoplay) {
            return Ok(None);
        }
        if !preferences.enabled {
            return Err("请先在语音设置中启用 Edge TTS。".into());
        }
        Ok(Some(speed))
    }
}

/// 获取应用共享数据库锁，网络请求期间释放。
fn connection(db: &Database) -> Result<MutexGuard<'_, Connection>, String> {
    db.0.lock().map_err(|_| DATABASE_ERROR.into())
}

/// 读取可展示的设置与凭据状态。
#[tauri::command]
pub fn get_speech(db: State<'_, Database>) -> Result<SettingsView, String> {
    let connection = connection(&db)?;
    settings::load(&connection).map(settings::Saved::view)
}

/// 保存语音偏好，密钥由 Windows 凭据管理器处理。
#[tauri::command]
pub fn save_speech(db: State<'_, Database>, draft: Draft) -> Result<SettingsView, String> {
    let mut connection = connection(&db)?;
    settings::save(&mut connection, draft)
}

/// 在不保存表单的情况下解析试用端点及其授权信息。
fn draft_target(db: &Database, draft: &mut Draft) -> Result<(Url, Option<String>), String> {
    let endpoint = draft.validate()?.ok_or(MISSING_ENDPOINT)?;
    if let Some(key) = draft.key.take() {
        return Ok((endpoint, Some(key)));
    }
    let connection = connection(db)?;
    let saved = settings::load(&connection)?;
    let key = read_key(&endpoint, saved.slot_for(&endpoint, draft.clear_key))?;
    Ok((endpoint, key))
}

/// 用编辑中的设置合成固定例句，前端可用作连通性测试或试听。
#[tauri::command]
pub async fn test_speech(db: State<'_, Database>, mut draft: Draft) -> Result<Response, String> {
    let (endpoint, key) = draft_target(&db, &mut draft)?;
    transport::synthesize(
        endpoint,
        key.as_deref(),
        SAMPLE,
        &draft.preferences.voice,
        draft.preferences.sentence_speed,
    )
    .await
    .map(Response::new)
}

/// 查询编辑中目标的可用英语音色。
#[tauri::command]
pub async fn list_voices(db: State<'_, Database>, mut draft: Draft) -> Result<Vec<String>, String> {
    let (endpoint, key) = draft_target(&db, &mut draft)?;
    transport::list_voices(endpoint, key.as_deref()).await
}

/// 用已保存设置生成发音，自动播放关闭时返回空二进制响应。
#[tauri::command]
pub async fn synthesize(
    db: State<'_, Database>,
    text: String,
    kind: Kind,
    automatic: bool,
) -> Result<Response, String> {
    let text = text.trim();
    let (endpoint, key, voice, speed, cache_key) = {
        let connection = connection(&db)?;
        let saved = settings::load(&connection)?;
        let preferences = &saved.preferences;
        let Some(speed) = kind.speed(preferences, automatic)? else {
            return Ok(Response::new(Vec::<u8>::new()));
        };
        if text.is_empty() || text.chars().count() > MAX_CHARACTERS {
            return Err("发音文本须为 1 至 2000 个字符。".into());
        }
        let endpoint = normalize_endpoint(&preferences.base_url)?.ok_or(MISSING_ENDPOINT)?;
        let slot = saved.slot_for(&endpoint, false);
        let cache_key = cache_key(&endpoint, slot, &preferences.voice, speed, text);
        if let Some(audio) = read_cache(&connection, &cache_key) {
            return Ok(Response::new(audio));
        }
        let key = read_key(&endpoint, slot)?;
        (endpoint, key, saved.preferences.voice, speed, cache_key)
    };
    let audio = transport::synthesize(endpoint, key.as_deref(), text, &voice, speed).await?;
    if let Ok(connection) = connection(&db) {
        write_cache(&connection, &cache_key, &audio);
    }
    Ok(Response::new(audio))
}

/// 服务、凭据或语音参数变化时使用独立缓存条目。
fn cache_key(endpoint: &Url, slot: Option<&str>, voice: &str, speed: f64, text: &str) -> String {
    let identity = format!(
        "edge-mp3-v1\n{endpoint}\n{}\n{voice}\n{speed}\n{text}",
        slot.unwrap_or_default()
    );
    format!("{:x}", Sha256::digest(identity.as_bytes()))
}

/// 读取可用缓存，缓存自成一表，故障时可以继续请求语音服务。
fn read_cache(connection: &Connection, key: &str) -> Option<Vec<u8>> {
    connection
        .execute_batch(
            "CREATE TABLE IF NOT EXISTS speech_cache (
            id INTEGER PRIMARY KEY,
            cache_key TEXT NOT NULL UNIQUE,
            mp3 BLOB NOT NULL
        );",
        )
        .ok()?;
    connection
        .query_row(
            "SELECT mp3 FROM speech_cache WHERE cache_key = ?1",
            [key],
            |row| row.get::<_, Vec<u8>>(0),
        )
        .optional()
        .ok()
        .flatten()
        .filter(|audio| transport::looks_like_mp3(audio))
}

/// 写入 MP3 并在同一个事务中限量，缓存故障不影响本次播放。
fn write_cache(connection: &Connection, key: &str, audio: &[u8]) {
    if let Ok(transaction) = connection.unchecked_transaction() {
        if transaction
            .execute(
                "INSERT OR REPLACE INTO speech_cache (cache_key, mp3) VALUES (?1, ?2)",
                params![key, audio],
            )
            .is_ok()
            && transaction
                .execute(
                    "DELETE FROM speech_cache WHERE id IN (
                    SELECT id FROM speech_cache ORDER BY id DESC LIMIT -1 OFFSET ?1
                )",
                    [CACHE_ENTRIES],
                )
                .is_ok()
        {
            let _ = transaction.commit();
        }
    }
}

#[cfg(test)]
mod tests;
