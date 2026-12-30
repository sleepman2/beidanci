use crate::platform::credentials;
use reqwest::Url;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Deserializer, Serialize};
use sha2::{Digest, Sha256};

use super::local::{pack_error, Pack};

/// 默认选择美式发音。
const DEFAULT_VOICE: &str = "en-US-AvaNeural";

/// 首版本地语音包提供的固定声线。
const LOCAL_VOICE: &str = "eleanor";

/// SQLite 读写错误使用中文摘要，避免返回底层内容。
pub(super) const DATABASE_ERROR: &str = "无法读写语音设置数据库。";

/// 已保存设置发生变化，调用方须重读后再继续。
pub(super) const STALE_REVISION: &str = "语音设置已更改，请重新读取设置。";

/// 无法识别本机配置时应停止发音分派。
const INVALID_LOCAL_SETTINGS: &str = "本机语音设置无效，请修复后重新读取设置。";

/// 学习发音使用的引擎。
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Engine {
    /// 使用已配置的高级在线服务，也是旧库的默认模式。
    #[default]
    Online,
    /// 只使用本机语音包。
    Local,
}

impl Engine {
    /// 返回 SQLite 中使用的稳定模式名。
    fn as_str(self) -> &'static str {
        match self {
            Self::Online => "online",
            Self::Local => "local",
        }
    }
}

/// 与在线地址和音色独立保存的本机偏好。
#[derive(PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct LocalPreferences {
    /// 学习发音模式。
    pub(super) engine: Engine,
    /// 本地引擎声线。
    local_voice: String,
    /// 本地模式是否允许学习页在后台预取。
    local_preload: bool,
}

impl Default for LocalPreferences {
    /// 无初始化记录时沿用旧版在线默认值。
    fn default() -> Self {
        Self {
            engine: Engine::Online,
            local_voice: LOCAL_VOICE.into(),
            local_preload: true,
        }
    }
}

/// 发音偏好与目标地址，允许尚未配置服务。
#[derive(Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Preferences {
    /// 服务的规范化合成端点，初始为空。
    pub(super) base_url: String,
    /// 学习时使用的英语音色 ID。
    pub(super) voice: String,
    /// 单词的语速倍数。
    pub(super) word_speed: f64,
    /// 例句的语速倍数。
    pub(super) sentence_speed: f64,
    /// 切换单词时是否自动发音，学习页预取独立于此开关。
    pub(super) auto_word: bool,
    /// 切换例句时是否自动发音。
    pub(super) auto_sentence: bool,
}

impl Default for Preferences {
    /// 未配置时保留音色预设，由用户主动开启自动发音。
    fn default() -> Self {
        Self {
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
    /// 旧表单省略时保留已保存的模式，显式空值无效。
    #[serde(default, deserialize_with = "present")]
    engine: Option<Engine>,
    /// 旧表单省略时保留已保存的本地音色。
    #[serde(default, deserialize_with = "present")]
    local_voice: Option<String>,
    /// 旧表单省略时保留已保存的本地预取开关。
    #[serde(default, deserialize_with = "present")]
    local_preload: Option<bool>,
    /// 新客户端提交的设置版本，旧版可省略。
    #[serde(default, deserialize_with = "present")]
    pub(super) expected_revision: Option<u64>,
}

/// 只有字段缺失才能走默认值，出现的字段必须符合其实际类型。
fn present<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
    deserializer: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(deserializer).map(Some)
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
    /// 与在线偏好一并返回的模式、本地音色和预取设置。
    #[serde(flatten)]
    local: LocalPreferences,
    /// 当前可用的本地语音组件信息。
    local_pack: Pack,
    /// 与已保存设置快照对应的进程内版本。
    revision: u64,
}

/// 数据库中的单行配置。
#[derive(Default)]
pub(super) struct Saved {
    /// 可展示、可持久化的发音偏好。
    pub(super) preferences: Preferences,
    /// Credential Manager 中的版本槽位，数据库只保存引用。
    pub(super) credential_slot: Option<String>,
    /// 已保存的引擎与本地选项。
    pub(super) local: LocalPreferences,
    /// 与该配置同时读取的进程内版本。
    pub(super) revision: u64,
}

impl Saved {
    /// 从当前配置生成可安全返回给设置页的内容。
    pub(super) fn view(self, local_pack: Pack) -> SettingsView {
        SettingsView {
            preferences: self.preferences,
            has_key: self.credential_slot.is_some(),
            local: self.local,
            local_pack,
            revision: self.revision,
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
    /// 将旧客户端省略的字段与当前已保存设置合并。
    pub(super) fn local_preferences(
        &self,
        saved: &LocalPreferences,
    ) -> Result<LocalPreferences, String> {
        let voice = self.local_voice.as_ref().unwrap_or(&saved.local_voice);
        if voice != LOCAL_VOICE {
            return Err("请选择有效的本地语音音色。".into());
        }
        Ok(LocalPreferences {
            engine: self.engine.unwrap_or(saved.engine),
            local_voice: voice.clone(),
            local_preload: self.local_preload.unwrap_or(saved.local_preload),
        })
    }

    /// 共享语速校验包含边界，并拒绝非有限数。
    pub(super) fn validate_speeds(&self) -> Result<(), String> {
        for speed in [self.preferences.word_speed, self.preferences.sentence_speed] {
            if !(0.5..=2.0).contains(&speed) {
                return Err("语速须在 0.5 至 2.0 倍之间。".into());
            }
        }
        Ok(())
    }

    /// 校验并规范化表单，空服务地址表示尚未配置，允许保存其他发音偏好。
    pub(super) fn validate(&mut self) -> Result<Option<Url>, String> {
        let endpoint = normalize_endpoint(&self.preferences.base_url)?;
        if !valid_voice(&self.preferences.voice) {
            return Err("请选择有效的英语音色。".into());
        }
        self.validate_speeds()?;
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

/// 首次调用时建表，未保存设置时返回默认值；旧库的 enabled 列仅保留用于兼容。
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
        );
        CREATE TABLE IF NOT EXISTS speech_local_settings (
            id INTEGER PRIMARY KEY CHECK (id = 1),
            engine TEXT NOT NULL CHECK (engine IN ('online', 'local')),
            local_voice TEXT NOT NULL CHECK (local_voice = 'eleanor'),
            local_preload INTEGER NOT NULL CHECK (local_preload IN (0, 1))
        );
        CREATE TEMP TABLE IF NOT EXISTS speech_revision (
            id INTEGER PRIMARY KEY CHECK (id = 1),
            revision INTEGER NOT NULL
        );",
        )
        .map_err(|_| DATABASE_ERROR)?;
    let (preferences, credential_slot) = connection
        .query_row(
            "SELECT base_url, voice, word_speed, sentence_speed, auto_word,
                auto_sentence, credential_slot FROM speech_settings WHERE id = 1",
            [],
            |row| {
                Ok((
                    Preferences {
                        base_url: row.get(0)?,
                        voice: row.get(1)?,
                        word_speed: row.get(2)?,
                        sentence_speed: row.get(3)?,
                        auto_word: row.get(4)?,
                        auto_sentence: row.get(5)?,
                    },
                    row.get(6)?,
                ))
            },
        )
        .optional()
        .map(|row| row.unwrap_or_default())
        .map_err(|_| DATABASE_ERROR)?;
    let local = connection
        .query_row(
            "SELECT engine, local_voice, local_preload FROM speech_local_settings WHERE id = 1",
            [],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, i64>(2)?,
                ))
            },
        )
        .optional()
        .map_err(|_| DATABASE_ERROR)?;
    let local = match local {
        None => LocalPreferences::default(),
        Some((engine, local_voice, preload)) => {
            let engine = match engine.as_str() {
                "online" => Engine::Online,
                "local" => Engine::Local,
                _ => return Err(INVALID_LOCAL_SETTINGS.into()),
            };
            if local_voice != LOCAL_VOICE || !matches!(preload, 0 | 1) {
                return Err(INVALID_LOCAL_SETTINGS.into());
            }
            LocalPreferences {
                engine,
                local_voice,
                local_preload: preload == 1,
            }
        }
    };
    Ok(Saved {
        preferences,
        credential_slot,
        local,
        revision: revision(connection)?,
    })
}

/// 为全新数据库写入离线默认模式，旧库即使没有发音记录也沿用升级前的行为。
pub(super) fn initialize_new_database(connection: &mut Connection) -> Result<(), String> {
    let transaction = connection.transaction().map_err(|_| DATABASE_ERROR)?;
    let existing = transaction
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master
             WHERE type = 'table' AND name IN ('tasks', 'speech_settings', 'speech_local_settings'))",
            [],
            |row| row.get::<_, bool>(0),
        )
        .map_err(|_| DATABASE_ERROR)?;
    if !existing {
        load(&transaction)?;
        transaction
            .execute(
                "INSERT INTO speech_local_settings (id, engine, local_voice, local_preload)
                 VALUES (1, 'local', ?1, 1)",
                [LOCAL_VOICE],
            )
            .map_err(|_| DATABASE_ERROR)?;
    }
    transaction.commit().map_err(|_| DATABASE_ERROR.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 只初始化空库，并在再次打开后的初始化中保留显式保存的模式及凭据引用。
    #[test]
    fn initializes_only_a_new_bundled_database() {
        let mut fresh = Connection::open_in_memory().unwrap();
        initialize_new_database(&mut fresh).unwrap();
        assert_eq!(load(&fresh).unwrap().local.engine, Engine::Local);
        fresh
            .execute("UPDATE speech_local_settings SET engine = 'online'", [])
            .unwrap();
        fresh.execute(
            "INSERT INTO speech_settings VALUES
             (1, 1, 'http://service.test/v1/audio/speech', 'en-GB-SoniaNeural', 0.85, 1.15, 1, 0, 'existing')",
            [],
        )
        .unwrap();
        initialize_new_database(&mut fresh).unwrap();
        let saved = load(&fresh).unwrap();
        assert_eq!(saved.local.engine, Engine::Online);
        assert_eq!(saved.preferences.voice, "en-GB-SoniaNeural");
        assert_eq!(saved.credential_slot.as_deref(), Some("existing"));

        let mut upgrade = Connection::open_in_memory().unwrap();
        crate::storage::init(&upgrade).unwrap();
        initialize_new_database(&mut upgrade).unwrap();
        assert_eq!(load(&upgrade).unwrap().local.engine, Engine::Online);
    }
}

/// 版本随连接重置，并与持久设置在同一事务里提交。
pub(super) fn revision(connection: &Connection) -> Result<u64, String> {
    connection
        .query_row(
            "SELECT revision FROM temp.speech_revision WHERE id = 1",
            [],
            |row| row.get(0),
        )
        .optional()
        .map(|revision| revision.unwrap_or(0))
        .map_err(|_| DATABASE_ERROR.into())
}

/// 旧客户端不传版本。已有版本的请求必须仍对应当前设置。
pub(super) fn check_revision(expected: Option<u64>, current: u64) -> Result<(), String> {
    if expected.is_some_and(|revision| revision != current) {
        return Err(STALE_REVISION.into());
    }
    Ok(())
}

/// 服务端点摘要和版本沿用旧版 Windows 的账号格式。
fn credential_account(endpoint: &str, slot: &str) -> String {
    format!("{:x}-{slot}", Sha256::digest(endpoint.as_bytes()))
}

/// 在持有数据库锁期间读取当前端点的密钥，使查询与修改有一致的顺序。
pub(super) fn read_key(endpoint: &Url, slot: Option<&str>) -> Result<Option<String>, String> {
    let Some(slot) = slot else { return Ok(None) };
    credentials::speech_read(&credential_account(endpoint.as_str(), slot)).map(Some)
}

/// 保存单行配置，提交失败时仍可使用上一次提交的密钥。
pub(super) fn save(
    connection: &mut Connection,
    draft: Draft,
    pack: &Pack,
) -> Result<(Saved, bool), String> {
    save_with_credentials(
        connection,
        draft,
        pack,
        credentials::speech_write,
        credentials::speech_delete,
    )
}

/// 持久化两种引擎的偏好；凭据后端可由独立 SQLite 测试替换。
pub(super) fn save_with_credentials(
    connection: &mut Connection,
    mut draft: Draft,
    pack: &Pack,
    write_key: impl FnOnce(&str, &str) -> Result<(), String>,
    delete_key: impl FnOnce(&str) -> Result<(), String>,
) -> Result<(Saved, bool), String> {
    let previous = load(connection)?;
    check_revision(draft.expected_revision, previous.revision)?;
    let local = draft.local_preferences(&previous.local)?;
    let mut slot = match local.engine {
        Engine::Local => {
            if draft.clear_key || draft.key.as_ref().is_some_and(|key| !key.is_empty()) {
                return Err("请切换至高级在线模式后再更新语音密钥。".into());
            }
            if previous.local.engine != Engine::Local && pack.status != "ready" {
                return Err(pack_error(pack));
            }
            draft.validate_speeds()?;
            // 离线表单不拥有隐藏的在线字段，按旧记录原样保留。
            draft
                .preferences
                .base_url
                .clone_from(&previous.preferences.base_url);
            draft
                .preferences
                .voice
                .clone_from(&previous.preferences.voice);
            previous.credential_slot.clone()
        }
        Engine::Online => {
            let endpoint = draft.validate()?;
            endpoint
                .as_ref()
                .and_then(|url| previous.slot_for(url, draft.clear_key))
                .map(str::to_owned)
        }
    };
    let transaction = connection.transaction().map_err(|_| DATABASE_ERROR)?;
    let new_credential = if let (Engine::Online, Some(key)) = (local.engine, draft.key) {
        // 新条目先写入，SQLite 提交后再删除旧条目，以免失败时丢失原凭据。
        let version: String = transaction
            .query_row("SELECT lower(hex(randomblob(16)))", [], |row| row.get(0))
            .map_err(|_| DATABASE_ERROR)?;
        let entry = credential_account(&draft.preferences.base_url, &version);
        slot = Some(version);
        Some((entry, key))
    } else {
        None
    };
    let preferences = draft.preferences;
    let changed = preferences != previous.preferences
        || local != previous.local
        || slot != previous.credential_slot;
    let revision = previous.revision + u64::from(changed);
    // 旧数据库的 enabled 列有非空约束；总开关已移除，保存时始终写入启用状态以兼容旧表。
    transaction.execute(
        "INSERT OR REPLACE INTO speech_settings (id, enabled, base_url, voice, word_speed,
            sentence_speed, auto_word, auto_sentence, credential_slot) VALUES (1, 1, ?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![preferences.base_url, preferences.voice, preferences.word_speed,
            preferences.sentence_speed, preferences.auto_word, preferences.auto_sentence, slot],
    ).map_err(|_| DATABASE_ERROR)?;
    transaction
        .execute(
            "INSERT OR REPLACE INTO speech_local_settings (id, engine, local_voice, local_preload)
                VALUES (1, ?1, ?2, ?3)",
            params![
                local.engine.as_str(),
                local.local_voice,
                local.local_preload
            ],
        )
        .map_err(|_| DATABASE_ERROR)?;
    if changed {
        transaction
            .execute(
                "INSERT OR REPLACE INTO temp.speech_revision (id, revision) VALUES (1, ?1)",
                [revision],
            )
            .map_err(|_| DATABASE_ERROR)?;
    }
    if let Some((entry, key)) = &new_credential {
        write_key(entry, key)?;
    }
    if transaction.commit().is_err() {
        if let Some((entry, _)) = new_credential {
            let _ = delete_key(&entry);
        }
        return Err(DATABASE_ERROR.into());
    }
    if previous.credential_slot != slot {
        if let Some(previous_slot) = previous.credential_slot.as_deref() {
            // 旧条目已无法被应用引用，清理由凭据管理器尽力完成。
            let account = credential_account(&previous.preferences.base_url, previous_slot);
            let _ = delete_key(&account);
        }
    }
    Ok((
        Saved {
            preferences,
            credential_slot: slot,
            local,
            revision,
        },
        changed,
    ))
}
