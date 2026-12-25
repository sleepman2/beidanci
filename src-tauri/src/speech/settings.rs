use reqwest::Url;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// 默认选择美式发音。
const DEFAULT_VOICE: &str = "en-US-AvaNeural";

/// SQLite 读写错误使用中文摘要，避免返回底层内容。
pub(super) const DATABASE_ERROR: &str = "无法读写语音设置数据库。";

/// 发音偏好与目标地址，允许尚未配置服务。
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Preferences {
    /// 学习页面是否允许通过语音服务发音。
    pub(super) enabled: bool,
    /// 服务的规范化合成端点，初始为空。
    pub(super) base_url: String,
    /// 学习时使用的英语音色 ID。
    pub(super) voice: String,
    /// 单词的语速倍数。
    pub(super) word_speed: f64,
    /// 例句的语速倍数。
    pub(super) sentence_speed: f64,
    /// 切换单词时是否自动发音及预取。
    pub(super) auto_word: bool,
    /// 切换例句时是否自动发音。
    pub(super) auto_sentence: bool,
}

impl Default for Preferences {
    /// 未配置时保留音色预设，由用户主动启用自动发音。
    fn default() -> Self {
        Self {
            enabled: false,
            base_url: String::new(),
            voice: DEFAULT_VOICE.into(),
            word_speed: 0.9,
            sentence_speed: 1.0,
            auto_word: false,
            auto_sentence: false,
        }
    }
}

/// 语音设置表单，仅在用户输入新密钥时跨 IPC 传入密钥。
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Draft {
    /// 可持久化的非密钥偏好。
    #[serde(flatten)]
    pub(super) preferences: Preferences,
    /// 当前操作提供的替换密钥，留空按目标决定是否复用。
    pub(super) key: Option<String>,
    /// 用户主动移除保存的密钥。
    pub(super) clear_key: bool,
}

/// 前端可见的设置，只报告是否存在凭据引用。
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SettingsView {
    /// 当前学习偏好。
    #[serde(flatten)]
    preferences: Preferences,
    /// 当前端点是否关联保存的凭据。
    has_key: bool,
}

/// 数据库中的单行配置。
#[derive(Default)]
pub(super) struct Saved {
    /// 可展示、可持久化的发音偏好。
    pub(super) preferences: Preferences,
    /// Credential Manager 中的版本槽位，数据库只保存引用。
    pub(super) credential_slot: Option<String>,
}

impl Saved {
    /// 从当前配置生成可安全返回给设置页的内容。
    pub(super) fn view(self) -> SettingsView {
        SettingsView {
            preferences: self.preferences,
            has_key: self.credential_slot.is_some(),
        }
    }

    /// 仅当规范化地址完全相同时才沿用凭据。
    pub(super) fn slot_for(&self, endpoint: &Url, clear_key: bool) -> Option<&str> {
        if !clear_key && self.preferences.base_url == endpoint.as_str() {
            self.credential_slot.as_deref()
        } else {
            None
        }
    }
}

impl Draft {
    /// 校验并规范化表单，空服务地址只允许用于保存无密钥偏好。
    pub(super) fn validate(&mut self) -> Result<Option<Url>, String> {
        let endpoint = normalize_endpoint(&self.preferences.base_url)?;
        if self.preferences.enabled && endpoint.is_none() {
            return Err(super::MISSING_ENDPOINT.into());
        }
        if !valid_voice(&self.preferences.voice) {
            return Err("请选择有效的英语音色。".into());
        }
        for speed in [self.preferences.word_speed, self.preferences.sentence_speed] {
            if !(0.5..=2.0).contains(&speed) {
                return Err("语速须在 0.5 至 2.0 倍之间。".into());
            }
        }
        self.key = self.key.take().filter(|key| !key.is_empty());
        if let Some(key) = &self.key {
            if endpoint.is_none() || self.clear_key {
                return Err("请填写服务地址，并取消移除密钥后再输入新密钥。".into());
            }
            validate_key(key)?;
        }
        self.preferences.base_url = endpoint
            .as_ref()
            .map(Url::as_str)
            .unwrap_or_default()
            .into();
        Ok(endpoint)
    }
}

/// 将根路径、版本路径和完整路径统一成同一合成端点。
pub(super) fn normalize_endpoint(value: &str) -> Result<Option<Url>, String> {
    let value = value.trim();
    if value.is_empty() {
        return Ok(None);
    }
    let mut url = Url::parse(value).map_err(|_| "请输入有效的 HTTP 或 HTTPS 服务地址。")?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || value.contains('\\')
        || value.contains(['\r', '\n', '\t'])
    {
        return Err("请输入不含账号、查询参数或片段的 HTTP 或 HTTPS 服务地址。".into());
    }
    let path = url.path().trim_end_matches('/');
    let path = if path.ends_with("/v1/audio/speech") {
        path.to_owned()
    } else if path.ends_with("/v1") {
        format!("{path}/audio/speech")
    } else {
        format!("{path}/v1/audio/speech")
    };
    url.set_path(&path);
    Ok(Some(url))
}

/// 接受服务返回的英语音色 ID 和手动选择的同类预设。
pub(super) fn valid_voice(voice: &str) -> bool {
    voice.starts_with("en-")
        && voice.len() > 3
        && voice.len() <= 80
        && voice
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
}

/// 拒绝会破坏 Bearer 请求头的字符，不把密钥放进错误信息。
pub(super) fn validate_key(key: &str) -> Result<(), String> {
    if key.is_empty() || key.len() > 1024 || !key.bytes().all(|byte| byte.is_ascii_graphic()) {
        return Err("密钥须为不含空白的可见 ASCII 字符，长度最多 1024。".into());
    }
    Ok(())
}

/// 首次调用时建表，未保存设置时返回默认值。
pub(super) fn load(connection: &Connection) -> Result<Saved, String> {
    connection
        .execute_batch(
            "CREATE TABLE IF NOT EXISTS speech_settings (
            id INTEGER PRIMARY KEY CHECK (id = 1),
            enabled INTEGER NOT NULL,
            base_url TEXT NOT NULL,
            voice TEXT NOT NULL,
            word_speed REAL NOT NULL,
            sentence_speed REAL NOT NULL,
            auto_word INTEGER NOT NULL,
            auto_sentence INTEGER NOT NULL,
            credential_slot TEXT
        );",
        )
        .map_err(|_| DATABASE_ERROR)?;
    connection
        .query_row(
            "SELECT enabled, base_url, voice, word_speed, sentence_speed, auto_word,
                auto_sentence, credential_slot FROM speech_settings WHERE id = 1",
            [],
            |row| {
                Ok(Saved {
                    preferences: Preferences {
                        enabled: row.get(0)?,
                        base_url: row.get(1)?,
                        voice: row.get(2)?,
                        word_speed: row.get(3)?,
                        sentence_speed: row.get(4)?,
                        auto_word: row.get(5)?,
                        auto_sentence: row.get(6)?,
                    },
                    credential_slot: row.get(7)?,
                })
            },
        )
        .optional()
        .map(|row| row.unwrap_or_default())
        .map_err(|_| DATABASE_ERROR.into())
}

/// 用地址的摘要与版本区分 Windows Credential Manager 的条目。
fn credential(endpoint: &str, slot: &str) -> Result<keyring::Entry, String> {
    #[cfg(target_os = "windows")]
    {
        let target = format!("{:x}-{slot}", Sha256::digest(endpoint.as_bytes()));
        keyring::Entry::new("beidanci.edge-tts", &target)
            .map_err(|_| "无法打开 Windows 凭据管理器。".into())
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (endpoint, slot);
        Err("语音密钥需要 Windows 凭据管理器。".into())
    }
}

/// 在持有数据库锁期间读取当前端点的密钥，使查询与修改有一致的顺序。
pub(super) fn read_key(endpoint: &Url, slot: Option<&str>) -> Result<Option<String>, String> {
    let Some(slot) = slot else { return Ok(None) };
    credential(endpoint.as_str(), slot)?
        .get_password()
        .map(Some)
        .map_err(|error| match error {
            keyring::Error::NoEntry => "已保存的语音密钥缺失，请重新输入或移除密钥。".into(),
            _ => "无法读取 Windows 凭据管理器中的语音密钥。".into(),
        })
}

/// 保存单行配置，提交失败时仍可使用上一次提交的密钥。
pub(super) fn save(connection: &mut Connection, mut draft: Draft) -> Result<SettingsView, String> {
    let endpoint = draft.validate()?;
    let previous = load(connection)?;
    let transaction = connection.transaction().map_err(|_| DATABASE_ERROR)?;
    let mut slot = endpoint
        .as_ref()
        .and_then(|url| previous.slot_for(url, draft.clear_key))
        .map(str::to_owned);
    let new_credential = if let Some(key) = draft.key {
        // 新条目先写入，SQLite 提交后再删除旧条目，以免失败时丢失原凭据。
        let version: String = transaction
            .query_row("SELECT lower(hex(randomblob(16)))", [], |row| row.get(0))
            .map_err(|_| DATABASE_ERROR)?;
        let entry = credential(&draft.preferences.base_url, &version)?;
        slot = Some(version);
        Some((entry, key))
    } else {
        None
    };
    let preferences = draft.preferences;
    transaction.execute(
        "INSERT OR REPLACE INTO speech_settings (id, enabled, base_url, voice, word_speed,
            sentence_speed, auto_word, auto_sentence, credential_slot) VALUES (1, ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![preferences.enabled, preferences.base_url, preferences.voice, preferences.word_speed,
            preferences.sentence_speed, preferences.auto_word, preferences.auto_sentence, slot],
    ).map_err(|_| DATABASE_ERROR)?;
    if let Some((entry, key)) = &new_credential {
        entry
            .set_password(key)
            .map_err(|_| "无法保存语音密钥到 Windows 凭据管理器。")?;
    }
    if transaction.commit().is_err() {
        if let Some((entry, _)) = new_credential {
            let _ = entry.delete_credential();
        }
        return Err(DATABASE_ERROR.into());
    }
    if previous.credential_slot != slot {
        if let Some(previous_slot) = previous.credential_slot.as_deref() {
            // 旧条目已无法被应用引用，清理由凭据管理器尽力完成。
            if let Ok(entry) = credential(&previous.preferences.base_url, previous_slot) {
                let _ = entry.delete_credential();
            }
        }
    }
    Ok(Saved {
        preferences,
        credential_slot: slot,
    }
    .view())
}
