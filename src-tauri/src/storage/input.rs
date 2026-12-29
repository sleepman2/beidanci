use std::collections::HashSet;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{Error, Result};

/// 创建和编辑命令共享的任务设置。
#[derive(Deserialize)]
pub(super) struct TaskForm {
    /// 任务列表显示的名称。
    pub name: String,
    /// 每批学习的单词数。
    pub batch: i64,
    /// 是否随机选取学习顺序。
    pub random: bool,
    /// 是否启用拼写题。
    pub spelling: bool,
}

/// 任务设置和断点记录的组大小使用同一组可选值。
fn valid_batch(batch: i64) -> bool {
    matches!(batch, 10 | 15 | 20)
}

impl TaskForm {
    /// 在进入 SQLite 前检查前端提交的任务设置。
    pub fn parse(form: Value) -> Result<Self> {
        let form: Self =
            serde_json::from_value(form).map_err(|_| Error::Invalid("任务设置格式不正确"))?;
        if form.name.trim().is_empty() || !valid_batch(form.batch) {
            return Err(Error::Invalid(
                "任务名称不能为空，每批词数只能为 10、15 或 20",
            ));
        }
        Ok(form)
    }
}

/// 调组时用同一任务版本提交新词和复习的完整断点。
#[derive(Deserialize)]
pub(super) struct Resize {
    /// 读取两份断点时的任务版本。
    pub version: i64,
    /// 调整后的新词断点，显式 null 表示没有断点。
    pub learn: Value,
    /// 调整后的复习断点，显式 null 表示没有断点。
    pub review: Value,
}

impl Resize {
    /// 解析调组载荷，保留断点的原始 JSON 字段。
    pub fn parse(value: Value) -> Result<Self> {
        serde_json::from_value(value).map_err(|_| Error::Invalid("调组记录格式不正确"))
    }
}

/// 学习和复习各有独立的持久化会话。
#[derive(Clone, Copy, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Mode {
    /// 新词学习会话。
    Learn,
    /// 到期复习会话。
    Review,
}

impl Mode {
    /// 提供 SQL 与会话 JSON 共用的模式键。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Learn => "learn",
            Self::Review => "review",
        }
    }
}

/// 一次答题在统计中所需的内容。
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Log {
    /// 日志对应的任务，必须与提交的任务一致。
    task_id: i64,
    /// 被记录的单词键，也是可选进度的归属键。
    pub key: String,
    /// 产生日志时的练习模式。
    mode: Mode,
    /// 前端提交的答题等级，范围为一至四。
    grade: u8,
    /// 答题时的 Unix 毫秒时间，用于概览筛选。
    pub at: i64,
    /// 单词是否在这次答题后完成结算。
    complete: bool,
}

/// 以单词键为粒度的全局熟词变动。
#[derive(Deserialize)]
pub(super) struct Mastered {
    /// 跨任务共享的单词键。
    pub key: String,
    /// 为真时标为熟词，为假时取消标记。
    pub value: bool,
}

/// 固定学习提交结构，保留会话和 FSRS 卡片的原始 JSON。
#[derive(Deserialize)]
pub(super) struct Change {
    /// 决定更新哪一种会话。
    pub mode: Mode,
    /// 要保存的会话，null 表示结束或清除会话。
    pub session: Value,
    /// 仅答题操作需要写入的统计日志。
    pub log: Option<Log>,
    /// 随日志结算更新的单词复习进度。
    pub progress: Option<Value>,
    /// 本步可选的全局熟词操作。
    pub mastered: Option<Mastered>,
}

/// 已经检查形状和字段关联，等待按任务校验单词归属的提交。
pub(super) struct ValidatedStep {
    /// 可直接持久化的提交载荷。
    pub change: Change,
    /// 本步所引用的单词键，用于一次性校验归属。
    pub keys: HashSet<String>,
}

impl ValidatedStep {
    /// 检查提交字段和关联约束，收集会话、日志与标熟所引用的词。
    pub fn parse(id: i64, value: Value) -> Result<Self> {
        let change: Change =
            serde_json::from_value(value).map_err(|_| Error::Invalid("学习记录格式不正确"))?;
        let mut keys = HashSet::new();
        if !change.session.is_null() {
            validate_session(&change.session, change.mode, &mut keys)?;
        }
        if let Some(log) = &change.log {
            if log.task_id != id
                || log.mode != change.mode
                || !(1..=4).contains(&log.grade)
                || log.at < 0
            {
                return Err(Error::Invalid(
                    "答题日志与任务或练习模式不匹配，或评分与时间无效",
                ));
            }
            keys.insert(log.key.clone());
        }
        if let Some(progress) = &change.progress {
            if !change.log.as_ref().is_some_and(|log| log.complete) {
                return Err(Error::Invalid("保存单词进度需要同时提交该词的结算日志"));
            }
            validate_progress(progress)?;
        }
        if let Some(mastered) = &change.mastered {
            validate_mastered_key(&mastered.key)?;
            // 标熟必须来自当前任务，取消时允许处理其他任务留下的全局标记。
            if mastered.value {
                keys.insert(mastered.key.clone());
            }
        }
        Ok(Self { change, keys })
    }
}

/// 按前端 String.trim 的字符集检查单词键，兼容 BOM 等词本空白。
fn is_js_whitespace(ch: char) -> bool {
    matches!(ch, '\u{0009}'..='\u{000D}' | '\u{0020}' | '\u{00A0}' | '\u{1680}'
        | '\u{2000}'..='\u{200A}' | '\u{2028}' | '\u{2029}' | '\u{202F}' | '\u{205F}'
        | '\u{3000}' | '\u{FEFF}')
}

/// 按共享契约生成任务与全局熟词使用的单词键。
fn normalize_key(word: &str) -> String {
    word.trim_matches(is_js_whitespace).to_lowercase()
}

/// 独立取消和随会话更新都要求传入规范化的熟词键。
pub(super) fn validate_mastered_key(key: &str) -> Result<()> {
    if key.is_empty() || normalize_key(key) != key {
        return Err(Error::Invalid("熟词标记的单词键格式不正确"));
    }
    Ok(())
}

/// 批量检查词本结构、规范化词键和任务内唯一性。
pub(super) fn validate_words(words: &[Value]) -> Result<()> {
    if words.is_empty() {
        return Err(Error::Invalid("词本至少需要一个单词"));
    }
    let mut keys = HashSet::new();
    for entry in words {
        let word = entry["word"]
            .as_str()
            .ok_or(Error::Invalid("词本中的单词格式不正确"))?;
        let key = entry["key"]
            .as_str()
            .ok_or(Error::Invalid("词本中的单词缺少唯一键"))?;
        if key.is_empty() || normalize_key(word) != key {
            return Err(Error::Invalid(
                "词本中的单词键必须是去除首尾空白后的小写单词",
            ));
        }
        if !keys.insert(key) {
            return Err(Error::Invalid("词本中的单词键重复"));
        }
        if !entry["meaning"]
            .as_str()
            .is_some_and(|meaning| !meaning.trim_matches(is_js_whitespace).is_empty())
        {
            return Err(Error::Invalid("单词的中文释义不能为空"));
        }
        let text_fields = ["phonetic", "uk", "mnemonic", "definition"];
        if !text_fields.iter().all(|field| entry[*field].is_string())
            || !["sentences", "phrases"].iter().all(|field| {
                entry[*field].as_array().is_some_and(|pairs| {
                    pairs
                        .iter()
                        .all(|pair| pair["en"].is_string() && pair["zh"].is_string())
                })
            })
        {
            return Err(Error::Invalid("词本中的单词详情格式不正确"));
        }
    }
    Ok(())
}

/// 检查会话结构，允许学习引擎决定队列阶段与计数之间的业务规则。
pub(super) fn validate_session(
    session: &Value,
    mode: Mode,
    keys: &mut HashSet<String>,
) -> Result<()> {
    if session["mode"].as_str() != Some(mode.as_str())
        || session
            .get("batch")
            .is_some_and(|batch| !batch.as_i64().is_some_and(valid_batch))
        || !["total", "finished", "marked"]
            .iter()
            .all(|field| session[*field].is_u64())
        || !session["revealed"].is_boolean()
        || !session["hint"].is_boolean()
        || !session
            .get("chosen")
            .is_some_and(|chosen| chosen.is_null() || chosen.is_string())
        || !session["draft"].is_string()
        || !session["options"]
            .as_array()
            .is_some_and(|options| options.iter().all(Value::is_string))
    {
        return Err(Error::Invalid("学习会话格式不正确或练习模式不一致"));
    }

    let queue = session["queue"]
        .as_array()
        .ok_or(Error::Invalid("学习队列格式不正确"))?;
    for item in queue {
        let key = item["key"]
            .as_str()
            .ok_or(Error::Invalid("学习队列缺少单词键"))?;
        if !matches!(
            item["stage"].as_str(),
            Some("choice" | "recall" | "reverse" | "spell" | "review")
        ) || !item["attempts"].is_u64()
            || !matches!(item["grade"].as_u64(), Some(1..=4))
        {
            return Err(Error::Invalid("学习队列中的题目格式不正确"));
        }
        keys.insert(key.to_owned());
    }

    let mistakes = session["mistakes"]
        .as_array()
        .ok_or(Error::Invalid("错词列表格式不正确"))?;
    for mistake in mistakes {
        let key = mistake
            .as_str()
            .ok_or(Error::Invalid("错词列表缺少单词键"))?;
        keys.insert(key.to_owned());
    }
    // 旧断点只有完成和标熟计数，新断点还保留扩组去重需要的词键。
    if let Some(processed) = session.get("processedKeys") {
        let processed = processed
            .as_array()
            .ok_or(Error::Invalid("已处理单词列表格式不正确"))?;
        for key in processed {
            let key = key
                .as_str()
                .ok_or(Error::Invalid("已处理单词列表缺少单词键"))?;
            keys.insert(key.to_owned());
        }
    }
    Ok(())
}

/// 写入时使用与学习引擎一致的毫秒时间戳，限制在 JavaScript 日期范围内。
fn is_card_date(value: &Value) -> bool {
    matches!(value.as_i64(), Some(0..=8_640_000_000_000_000))
}

/// 检查调度器依赖的字段，确保首页与卡片引用相同的复习时间。
pub(super) fn validate_progress(progress: &Value) -> Result<()> {
    let card = &progress["card"];
    let counts = [
        "elapsed_days",
        "scheduled_days",
        "learning_steps",
        "reps",
        "lapses",
    ];
    let state = &card["state"];
    if progress["due"] != card["due"]
        || !is_card_date(&card["due"])
        || !card["stability"].is_number()
        || !card["difficulty"].is_number()
        || !counts.iter().all(|name| card[*name].is_number())
        || !(matches!(state.as_u64(), Some(0..=3))
            || matches!(
                state.as_str(),
                Some("New" | "Learning" | "Review" | "Relearning")
            ))
        || card
            .get("last_review")
            .is_some_and(|date| !date.is_null() && !is_card_date(date))
    {
        return Err(Error::Invalid("单词复习进度格式不正确"));
    }
    Ok(())
}
