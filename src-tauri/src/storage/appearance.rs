#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, HashMap};

use rusqlite::{params, Connection, Transaction, TransactionBehavior};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tauri::{AppHandle, State, Theme};

use super::{with_database, Error, Result};
use crate::Database;

/// 日间内置主题按界面顺序排列，首项为默认主题。
const LIGHT_THEMES: [&str; 4] = ["shici-light", "paper", "sky", "sakura"];

/// 夜间内置主题按界面顺序排列，首项为默认主题。
const DARK_THEMES: [&str; 4] = ["shici-dark", "ocean", "dusk", "charcoal"];

/// 自定义主题允许覆盖的颜色，答题成功沿用 accent 和 soft。
const COLOR_KEYS: [&str; 20] = [
    "ink",
    "muted",
    "accent",
    "accentHover",
    "onAccent",
    "canvas",
    "paper",
    "soft",
    "line",
    "error",
    "errorBg",
    "reviewInk",
    "reviewBg",
    "subtle",
    "secondaryInk",
    "chartLearn",
    "chartReview",
    "heroBg",
    "heroOverlay",
    "heroText",
];

/// 当前采用的明暗模式，和两组主题的选择独立保存。
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Mode {
    /// 固定使用日间主题和浅色标题栏。
    Light,
    /// 固定使用夜间主题和深色标题栏。
    Dark,
    /// 页面与原生标题栏都随系统外观变化。
    System,
}

impl Mode {
    /// 旧版布尔设置只能表示固定的日间或夜间模式。
    fn from_legacy(dark: bool) -> Self {
        if dark {
            Self::Dark
        } else {
            Self::Light
        }
    }

    /// 旧版只有固定夜间对应 true，跟随系统回退到日间。
    fn legacy_dark(self) -> bool {
        self == Self::Dark
    }

    /// SQLite 使用与 IPC 一致的模式名称。
    fn as_str(self) -> &'static str {
        match self {
            Self::Light => "light",
            Self::Dark => "dark",
            Self::System => "system",
        }
    }

    /// 跟随系统时清除应用级的原生主题覆盖。
    fn native_theme(self) -> Option<Theme> {
        match self {
            Self::Light => Some(Theme::Light),
            Self::Dark => Some(Theme::Dark),
            Self::System => None,
        }
    }
}

/// 自定义主题只保存相对于内置基底的颜色覆盖。
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct CustomTheme {
    /// 前端生成的标准小写 UUID v4，供选择项引用。
    id: String,
    /// 去掉首尾空白后的显示名称。
    name: String,
    /// 确定配色继承和明暗分组的内置主题。
    base: String,
    /// 稀疏颜色覆盖，未提供的键继承基底。
    colors: BTreeMap<String, String>,
}

/// 与模式分别存储的主题快照。
#[derive(Deserialize, Serialize)]
struct Themes {
    /// 日间模式使用的内置或自定义主题 ID。
    light: String,
    /// 夜间模式使用的内置或自定义主题 ID。
    dark: String,
    /// 按用户创建顺序保存的自定义主题。
    custom: Vec<CustomTheme>,
}

impl Default for Themes {
    /// 新库及损坏快照使用两组内置默认主题。
    fn default() -> Self {
        Self {
            light: LIGHT_THEMES[0].into(),
            dark: DARK_THEMES[0].into(),
            custom: Vec::new(),
        }
    }
}

impl CustomTheme {
    /// 校验并规范化主题，只把有效且不重复的 ID 登记到分组表。
    fn register(&mut self, groups: &mut HashMap<String, bool>) -> Result<()> {
        let Some(dark) = builtin_is_dark(&self.base) else {
            return Err(Error::Invalid("自定义主题必须使用内置主题作为基底"));
        };
        if !valid_theme_id(&self.id) || groups.contains_key(&self.id) {
            return Err(Error::Invalid("自定义主题 ID 无效或重复"));
        }
        let name = self.name.trim();
        if !(1..=32).contains(&name.chars().count()) {
            return Err(Error::Invalid("自定义主题名称须为 1 至 32 个字符"));
        }
        if name.len() != self.name.len() {
            self.name = name.to_owned();
        }
        for (key, color) in &self.colors {
            if !COLOR_KEYS.contains(&key.as_str())
                || !color.strip_prefix('#').is_some_and(|hex| {
                    hex.len() == 6 && hex.bytes().all(|byte| byte.is_ascii_hexdigit())
                })
            {
                return Err(Error::Invalid("主题颜色须使用支持的键和 #RRGGBB 格式"));
            }
        }
        groups.insert(self.id.clone(), dark);
        Ok(())
    }
}

impl Themes {
    /// 保存入口要求自定义主题和两组引用全部有效。
    fn validate(&mut self) -> Result<()> {
        let mut groups = HashMap::new();
        for theme in &mut self.custom {
            theme.register(&mut groups)?;
        }
        for (id, dark) in [(&self.light, false), (&self.dark, true)] {
            if !matches_group(id, dark, &groups) {
                return Err(Error::Invalid("所选主题不存在或不属于对应的明暗分组"));
            }
        }
        Ok(())
    }

    /// 读取快照时保留每个有效主题，只回退引用失效的分组。
    fn recover(json: &str) -> Self {
        let mut themes = Self::default();
        let Ok(Value::Object(mut snapshot)) = serde_json::from_str(json) else {
            return themes;
        };

        let mut groups = HashMap::new();
        if let Some(Value::Array(custom)) = snapshot.remove("custom") {
            for entry in custom {
                if let Ok(mut theme) = serde_json::from_value::<CustomTheme>(entry) {
                    if theme.register(&mut groups).is_ok() {
                        themes.custom.push(theme);
                    }
                }
            }
        }

        for (key, dark, selected) in [
            ("light", false, &mut themes.light),
            ("dark", true, &mut themes.dark),
        ] {
            if let Some(Value::String(id)) = snapshot.remove(key) {
                if matches_group(&id, dark, &groups) {
                    *selected = id;
                }
            }
        }
        themes
    }
}

/// 选择必须引用该分组的内置主题或已通过校验的自定义主题。
fn matches_group(id: &str, dark: bool, groups: &HashMap<String, bool>) -> bool {
    builtin_is_dark(id).or_else(|| groups.get(id).copied()) == Some(dark)
}

/// 返回内置主题的明暗分组，自定义 ID 由其基底决定分组。
fn builtin_is_dark(id: &str) -> Option<bool> {
    if LIGHT_THEMES.contains(&id) {
        Some(false)
    } else if DARK_THEMES.contains(&id) {
        Some(true)
    } else {
        None
    }
}

/// 校验 crypto.randomUUID() 生成的小写 UUID v4 表示。
fn valid_theme_id(id: &str) -> bool {
    id.len() == 36
        && id.bytes().enumerate().all(|(index, byte)| match index {
            8 | 13 | 18 | 23 => byte == b'-',
            14 => byte == b'4',
            19 => matches!(byte, b'8' | b'9' | b'a' | b'b'),
            _ => matches!(byte, b'0'..=b'9' | b'a'..=b'f'),
        })
}

/// 外观 IPC 的完整输入和输出。
#[derive(Deserialize, Serialize)]
pub struct Appearance {
    /// 当前明暗模式。
    mode: Mode,
    /// 与 mode 同级传输的选择和自定义主题。
    #[serde(flatten)]
    themes: Themes,
}

/// 优先读取新表的模式，旧库按原有日夜开关恢复。主题快照损坏时保留模式。
fn get_appearance_in(conn: &Connection) -> Result<Appearance> {
    Ok(conn.query_row(
        "SELECT prefs.mode, prefs.themes, legacy.dark
         FROM (SELECT 1 AS id) AS singleton
         LEFT JOIN appearance_preferences AS prefs USING (id)
         LEFT JOIN appearance AS legacy USING (id)",
        [],
        |row| {
            let mode = match row.get_ref(0)?.as_str() {
                Ok("light") => Mode::Light,
                Ok("dark") => Mode::Dark,
                Ok("system") => Mode::System,
                _ => Mode::from_legacy(row.get::<_, Option<bool>>(2)?.unwrap_or(false)),
            };
            let themes = row
                .get_ref(1)?
                .as_str()
                .ok()
                .map(Themes::recover)
                .unwrap_or_default();
            Ok(Appearance { mode, themes })
        },
    )?)
}

/// 将主题快照和旧版布尔列写入同一事务，由调用方提交。
fn write_appearance(tx: &Transaction<'_>, appearance: &Appearance) -> Result<()> {
    let themes = serde_json::to_string(&appearance.themes)?;
    tx.execute(
        "INSERT INTO appearance_preferences (id, mode, themes) VALUES (1, ?1, ?2)
         ON CONFLICT (id) DO UPDATE SET mode = excluded.mode, themes = excluded.themes",
        params![appearance.mode.as_str(), themes],
    )?;
    tx.execute(
        "INSERT INTO appearance (id, dark) VALUES (1, ?1)
         ON CONFLICT (id) DO UPDATE SET dark = excluded.dark",
        [appearance.mode.legacy_dark()],
    )?;
    Ok(())
}

/// 校验完整草稿后原子替换两个表的偏好。
fn save_appearance_in(conn: &mut Connection, mut draft: Appearance) -> Result<()> {
    draft.themes.validate()?;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    write_appearance(&tx, &draft)?;
    tx.commit()?;
    Ok(())
}

/// 兼容旧版的明暗切换，同时保留已恢复的主题选择并同步两个表。
pub(super) fn dark_mode_in(conn: &mut Connection, dark: Option<bool>) -> Result<Mode> {
    let Some(dark) = dark else {
        return Ok(get_appearance_in(conn)?.mode);
    };

    // 先锁定写事务再读取主题，避免兼容调用覆盖另一连接刚保存的选择。
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let mut appearance = get_appearance_in(&tx)?;
    appearance.mode = Mode::from_legacy(dark);
    write_appearance(&tx, &appearance)?;
    tx.commit()?;
    Ok(appearance.mode)
}

/// 读取外观并同步桌面原生标题栏，供页面启动时恢复；移动端由页面自行应用主题。
#[tauri::command]
pub fn get_appearance(
    app: AppHandle,
    db: State<'_, Database>,
) -> std::result::Result<Appearance, String> {
    with_database(db, |conn| {
        let appearance = get_appearance_in(conn)?;
        crate::platform::set_native_theme(&app, appearance.mode.native_theme());
        Ok(appearance)
    })
}

/// 草稿提交成功后再同步桌面原生标题栏，移动端保留应用内主题。
#[tauri::command]
pub fn save_appearance(
    app: AppHandle,
    db: State<'_, Database>,
    draft: Appearance,
) -> std::result::Result<(), String> {
    with_database(db, |conn| {
        let mode = draft.mode;
        save_appearance_in(conn, draft)?;
        crate::platform::set_native_theme(&app, mode.native_theme());
        Ok(())
    })
}

/// 兼容旧版布尔 IPC，桌面端继续同步原生标题栏，移动端只更新应用内主题。
#[tauri::command]
pub fn dark_mode(
    app: AppHandle,
    db: State<'_, Database>,
    dark: Option<bool>,
) -> std::result::Result<bool, String> {
    with_database(db, |conn| {
        let mode = dark_mode_in(conn, dark)?;
        crate::platform::set_native_theme(&app, mode.native_theme());
        Ok(mode.legacy_dark())
    })
}
