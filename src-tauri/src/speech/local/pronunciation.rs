//! 离线英语读音和 Kitten 模型输入。语音包提供 CMU 音素字典和模型词表。

mod heteronyms;
mod numbers;
mod text;

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

use self::text::{Kind, Unit};

/// Eleanor 声线矩阵只有 510 行，边界及停顿均占用输入位置。
const MAX_IDS: usize = 510;
/// 每段占用一个起始符、一个尾部停顿和一个结束符。
const FRAME_IDS: usize = 3;
/// Kitten 的起止边界未列在 vocab.json。
const BOUNDARY_ID: i64 = 0;
/// Kitten 训练配方在结束边界之前加入 ID 为 10 的停顿。
const END_PAUSE_ID: i64 = 10;
/// 固定 Pico 权重的词嵌入上界。
const VOCAB_SIZE: i64 = 178;
/// 不可拆的模型输入过长时沿用同一个中文提示。
const TOO_LONG: &str = "本地语音输入过长，请缩短文本";

/// 在本地加载一份读音词典，复用同一套规则供点播和预取调用。
pub(super) struct Pronunciation {
    /// Kitten CMU 原版词典，词条使用 Misaki 美式音素。
    dictionary: HashMap<String, String>,
    /// 模型自己的音素、标点和空格 ID。
    vocab: HashMap<char, i64>,
}

/// 切分时句末优先于分句标点，最后使用单词边界。
#[derive(Clone, Copy, Eq, Ord, PartialEq, PartialOrd)]
enum Break {
    /// 普通词边界。
    Word,
    /// 分句或长破折号。
    Clause,
    /// 句末标点。
    Sentence,
}

/// 一个可朗读词或字母及其后标点是不可拆分的模型单位。
struct Piece {
    /// 已映射为模型输入的音素及标点。
    ids: Vec<i64>,
    /// 本单元之后的停顿优先级。
    end: Break,
}

impl Pronunciation {
    /// 读取随包 JSON 并校验模型边界和标点所需的词表。
    pub(super) fn new(dictionary: &[u8], vocab: &[u8]) -> Result<Self, String> {
        let dictionary: HashMap<String, String> =
            serde_json::from_slice(dictionary).map_err(|_| "本地语音词典格式无效")?;
        let vocab: HashMap<char, i64> =
            serde_json::from_slice(vocab).map_err(|_| "本地语音词表格式无效")?;
        let ids: HashSet<_> = vocab.values().copied().collect();
        if dictionary.is_empty()
            || ids.len() != vocab.len()
            || ids.iter().any(|id| !(1..VOCAB_SIZE).contains(id))
            || vocab.get(&'…') != Some(&END_PAUSE_ID)
            || !" ,.!?;:—".chars().all(|ch| vocab.contains_key(&ch))
        {
            return Err("本地语音词典或词表与模型不匹配，请修复语音组件".into());
        }
        Ok(Self { dictionary, vocab })
    }

    /// 生成可直接送入模型的完整 ID 序列。只在整段文本成功解析后返回结果。
    pub(super) fn segments(&self, text: &str, hint: Option<&str>) -> Result<Vec<Vec<i64>>, String> {
        self.segments_with(text, hint, |word| self.local_forms(word))
    }

    /// 在确切词条之后使用本地词形规则，无法判定则终止整个请求。
    fn segments_with(
        &self,
        text: &str,
        hint: Option<&str>,
        fallback: impl Fn(&str) -> Option<String>,
    ) -> Result<Vec<Vec<i64>>, String> {
        let units = text::normalize(text)?;
        let single_word = units
            .iter()
            .filter(|unit| !matches!(unit.kind, Kind::Pause(_)))
            .count()
            == 1;
        let hint = hint.filter(|_| single_word);
        let mut pieces: Vec<Piece> = Vec::new();
        for sentence in
            units.split_inclusive(|unit| matches!(unit.kind, Kind::Pause('.' | '!' | '?' | '…')))
        {
            for (index, unit) in sentence.iter().enumerate() {
                let phones = match &unit.kind {
                    Kind::Pause(mark) => {
                        if let Some(last) = pieces.last_mut() {
                            last.ids.push(self.vocab[mark]);
                            let boundary = if matches!(mark, '.' | '!' | '?' | '…') {
                                Break::Sentence
                            } else {
                                Break::Clause
                            };
                            last.end = last.end.max(boundary);
                        }
                        continue;
                    }
                    Kind::Letter(letter, possessive) => {
                        let base = letter_phones(*letter);
                        if *possessive {
                            Cow::Owned(append_plural(base))
                        } else {
                            Cow::Borrowed(base)
                        }
                    }
                    Kind::Word(word) => self
                        .resolve(word, sentence, index, hint, &fallback)
                        .ok_or_else(|| text::unknown(unit.source))?,
                };
                if phones.is_empty() {
                    return Err(text::unknown(unit.source));
                }
                let ids = phones
                    .chars()
                    .map(|ch| {
                        self.vocab
                            .get(&ch)
                            .copied()
                            .ok_or("本地语音含有模型不支持的音素，请修复语音组件")
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                pieces.push(Piece {
                    ids,
                    end: Break::Word,
                });
            }
        }
        if pieces.is_empty() {
            return Err("没有可供本地朗读的英文文字".into());
        }
        segment(&pieces, self.vocab[&' '])
    }

    /// 读音顺序为审校变体、真实词典、审校补录和可靠的本地词形派生。
    fn resolve<'a>(
        &'a self,
        word: &str,
        sentence: &[Unit<'_>],
        index: usize,
        hint: Option<&str>,
        fallback: &impl Fn(&str) -> Option<String>,
    ) -> Option<Cow<'a, str>> {
        // 定冠词在元音音素前用 /ði/，按发音判断 hour、unique 等不规则词首。
        if word == "the" && sentence.get(index + 1).is_some_and(|unit| {
            matches!(&unit.kind, Kind::Word(next) if self.base(next).is_some_and(starts_with_vowel))
                || matches!(unit.kind, Kind::Letter(ch, _) if starts_with_vowel(letter_phones(ch)))
        }) {
            return Some(Cow::Borrowed("ði"));
        }
        heteronyms::select(word, sentence, index, hint)
            .or_else(|| self.base(word))
            .map(Cow::Borrowed)
            .or_else(|| fallback(word).map(Cow::Owned))
    }

    /// 优先查原词，再查审校的美式同音拼写和补录词条。
    fn base(&self, word: &str) -> Option<&str> {
        let lookup = |spelling: &str| {
            self.dictionary
                .get(spelling)
                .map(String::as_str)
                .filter(|entry| !entry.trim().is_empty())
        };
        lookup(word)
            .or_else(|| american_spelling(word).and_then(lookup))
            .or_else(|| supplemental(word))
    }

    /// 对未知词仅尝试已知词干的规则变化及明确连字符复合词。
    fn local_forms(&self, word: &str) -> Option<String> {
        if let Some(base) = word.strip_suffix("'s").and_then(|stem| self.base(stem)) {
            return Some(append_plural(base));
        }
        if word.contains('-') {
            let mut result = Vec::new();
            for part in word.split('-') {
                let phones = self
                    .base(part)
                    .map(str::to_owned)
                    .or_else(|| self.inflect(part))?;
                result.push(phones);
            }
            return Some(result.join(" "));
        }
        self.inflect(word)
    }

    /// 只从现有词干生成规则的复数、过去式或现在分词。
    fn inflect(&self, word: &str) -> Option<String> {
        for (suffix, restore) in [("ies", "y"), ("es", ""), ("s", "")] {
            if let Some(stem) = word.strip_suffix(suffix).filter(|stem| stem.len() >= 2) {
                let root = format!("{stem}{restore}");
                // -es 仅由咝音结尾词干派生，其他结尾优先匹配 -s。
                if let Some(base) = self
                    .base(&root)
                    .filter(|base| suffix != "es" || ends_with_sibilant(base))
                {
                    return Some(append_plural(base));
                }
            }
        }
        for (suffix, past) in [("ed", true), ("ing", false)] {
            let Some(stem) = word.strip_suffix(suffix).filter(|stem| stem.len() >= 2) else {
                continue;
            };
            let y = if past {
                stem.strip_suffix('i').map(|s| format!("{s}y"))
            } else {
                None
            };
            let final_e = format!("{stem}e");
            let bytes = stem.as_bytes();
            let doubled = bytes.len() >= 3
                && bytes[bytes.len() - 1] == bytes[bytes.len() - 2]
                && b"bdgmnprt".contains(&bytes[bytes.len() - 1]);
            let simple = [
                y.as_deref(),
                doubled.then(|| &stem[..stem.len() - 1]),
                Some(stem),
                (!stem.ends_with('e')).then_some(final_e.as_str()),
            ];
            let base = simple
                .into_iter()
                .flatten()
                .find_map(|root| self.base(root));
            if let Some(base) = base {
                let ending = if past {
                    match base.chars().next_back()? {
                        'd' | 't' => "ᵻd",
                        'p' | 'k' | 'f' | 'θ' | 's' | 'ʃ' | 'ʧ' => "t",
                        _ => "d",
                    }
                } else {
                    "ɪŋ"
                };
                return Some(format!("{base}{ending}"));
            }
        }
        None
    }
}

/// 只映射词书中核对过的同音拼写，不对任意单词替换字母组合。
fn american_spelling(word: &str) -> Option<&'static str> {
    Some(match word {
        "ageing" => "aging",
        "anaemia" => "anemia",
        "analyse" => "analyze",
        "authorise" => "authorize",
        "authorised" => "authorized",
        "behavioural" => "behavioral",
        "calibre" => "caliber",
        "chilli" => "chili",
        "civilisation" => "civilization",
        "colouration" => "coloration",
        "colourful" => "colorful",
        "dialled" => "dialed",
        "familiarise" => "familiarize",
        "favourable" => "favorable",
        "favourably" => "favorably",
        "flavour" => "flavor",
        "foetus" => "fetus",
        "generalise" => "generalize",
        "haemorrhage" => "hemorrhage",
        "haemorrhagic" => "hemorrhagic",
        "industrialise" => "industrialize",
        "instalment" => "installment",
        "jewellery" => "jewelry",
        "labourer" => "laborer",
        "litre" => "liter",
        "manoeuvre" => "maneuver",
        "offence" => "offense",
        "organise" => "organize",
        "palaeozoic" => "paleozoic",
        "paralyse" => "paralyze",
        "paralysed" => "paralyzed",
        "pretence" => "pretense",
        "pyjamas" => "pajamas",
        "splendour" => "splendor",
        "sulphide" => "sulfide",
        "sulphuric" => "sulfuric",
        "tumour" => "tumor",
        "vapour" => "vapor",
        "vigour" => "vigor",
        _ => return None,
    })
}

/// 使用真实模型词表补齐字典缺失的普通词和固定样本中的专名。
fn supplemental(word: &str) -> Option<&'static str> {
    Some(match word {
        "conductance" => "kəndˈʌktəns",
        "koufman" => "kˈɔfmən",
        "lithosphere" => "lˈɪθəsfˌɪɹ",
        "lithospheric" => "lˌɪθəsfˈɛɹɪk",
        "mafic" => "mˈæfɪk",
        // Ms 的称谓读法和 Miss 的词尾不同，词典没有 miz 条目。
        "miz" => "mˈɪz",
        "namespace" => "nˈAmspˌAs",
        "pepsin" => "pˈɛpsɪn",
        "systematize" => "sˈɪstəmətˌIz",
        "trilobite" => "tɹˈIləbˌIt",
        "windsock" => "wˈɪndsˌɑk",
        // 大量级序数由数字展开生成，词典缺词时继续保持序数的词尾。
        "trillionth" => "tɹˈɪljənθ",
        "quadrillionth" => "kwɑdɹˈɪljənθ",
        "quintillionth" => "kwɪntˈɪljənθ",
        _ => return None,
    })
}

/// 明确标注为缩写或型号的 ASCII 英文字母才采用字母名。
fn letter_phones(ch: char) -> &'static str {
    // 字母按美式英语拼读，W 包含两个独立音节组。
    const NAMES: [&str; 26] = [
        "ˈA",
        "bˈi",
        "sˈi",
        "dˈi",
        "ˈi",
        "ˈɛf",
        "ʤˈi",
        "ˈAʧ",
        "ˈI",
        "ʤˈA",
        "kˈA",
        "ˈɛl",
        "ˈɛm",
        "ˈɛn",
        "ˈO",
        "pˈi",
        "kjˈu",
        "ˈɑɹ",
        "ˈɛs",
        "tˈi",
        "jˈu",
        "vˈi",
        "dˈʌbəl jˌu",
        "ˈɛks",
        "wˈI",
        "zˈi",
    ];
    NAMES[usize::from(ch as u8 - b'a')]
}

/// 元音判定使用音素而不是英文词首拼写。
fn starts_with_vowel(phones: &str) -> bool {
    phones
        .trim_start_matches(['ˈ', 'ˌ'])
        .starts_with(|ch| "AIQOWYaiueoɑæɔəɚɛɜɪʊʌᵻ".contains(ch))
}

/// 咝音后的复数和所有格有独立的附加音节。
fn ends_with_sibilant(phones: &str) -> bool {
    phones.ends_with(['s', 'z', 'ʃ', 'ʒ', 'ʧ', 'ʤ'])
}

/// 根据已知词尾的发音选择英语规则复数或所有格的变体。
fn append_plural(phones: &str) -> String {
    let suffix = if ends_with_sibilant(phones) {
        "ᵻz"
    } else if phones.ends_with(['p', 't', 'k', 'f', 'θ']) {
        "s"
    } else {
        "z"
    };
    format!("{phones}{suffix}")
}

/// 仅在超限时切分，优先使用当前可容纳范围内最靠后的高优先级边界。
fn segment(pieces: &[Piece], space: i64) -> Result<Vec<Vec<i64>>, String> {
    let budget = MAX_IDS - FRAME_IDS;
    if pieces.iter().any(|piece| piece.ids.len() > budget) {
        return Err(TOO_LONG.into());
    }
    let mut out = Vec::new();
    let mut start = 0;
    while start < pieces.len() {
        let mut size = 0;
        let mut end = start;
        let mut preferred = (Break::Word, start);
        while let Some(piece) = pieces.get(end) {
            let next = size + piece.ids.len() + usize::from(end != start);
            if next > budget {
                break;
            }
            size = next;
            end += 1;
            if piece.end >= preferred.0 {
                preferred = (piece.end, end);
            }
        }
        if end < pieces.len() {
            end = preferred.1;
        }
        let mut ids = Vec::with_capacity(size + FRAME_IDS);
        ids.push(BOUNDARY_ID);
        for (index, piece) in pieces[start..end].iter().enumerate() {
            if index > 0 {
                ids.push(space);
            }
            ids.extend_from_slice(&piece.ids);
        }
        ids.extend([END_PAUSE_ID, BOUNDARY_ID]);
        out.push(ids);
        start = end;
    }
    Ok(out)
}

#[cfg(test)]
mod tests;
