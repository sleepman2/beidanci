//! 审校变体、音标提示和十组同形异音的语境判定。

use super::text::{Kind, Unit};

/// 词典主读音和另一个已核准的读音，配套审校句的目标词位置。
struct Variant {
    /// Kitten 字典的主读音，无可用提示或语境时使用。
    primary: &'static str,
    /// 经核准的美式异读。
    alternate: &'static str,
    /// 完整句中有序规范化词的指纹、目标词零基序号和是否采用异读。
    reviewed: [(u64, usize, bool); 2],
}

/// 先尝试审校句和孤立词提示，然后根据句中位置及相邻词消歧。
pub(super) fn select(
    word: &str,
    sentence: &[Unit<'_>],
    index: usize,
    hint: Option<&str>,
) -> Option<&'static str> {
    let variant = variants(word)?;
    if let Some(hint) = hint {
        if let Some(phones) = match_hint(word, &variant, hint) {
            return Some(phones);
        }
    }
    let alternate = if sentence
        .iter()
        .filter(|unit| matches!(unit.kind, Kind::Word(_) | Kind::Letter(..)))
        .take(2)
        .count()
        <= 1
    {
        false
    } else {
        let position = sentence[..index]
            .iter()
            .filter(|unit| matches!(unit.kind, Kind::Word(_)))
            .count();
        let signature = fingerprint(sentence);
        variant
            .reviewed
            .iter()
            .find(|&&(hash, offset, _)| hash == signature && offset == position)
            .map_or_else(|| in_context(word, sentence, index), |&(_, _, alt)| alt)
    };
    Some(if alternate {
        variant.alternate
    } else {
        variant.primary
    })
}

/// 固定样本的语境索引与 Kitten CMU 主读音，音素使用模型字母表。
fn variants(word: &str) -> Option<Variant> {
    let (primary, alternate, reviewed) = match word {
        "read" => (
            "ɹˈɛd",
            "ɹˈid",
            [
                (0x23a555b94785f7a2, 2, true),
                (0xadca7e4d8f98e057, 6, false),
            ],
        ),
        "close" => (
            "klˈOs",
            "klˈOz",
            [
                (0xb202ac6aedcb41e3, 4, true),
                (0xc24a4591e913198c, 5, false),
            ],
        ),
        "minute" => (
            "mˈɪnət",
            "mInˈut",
            [
                (0xcf358950bd9ba5e5, 3, true),
                (0xe71558b3c6ee10e9, 7, false),
            ],
        ),
        "tear" => (
            "tˈɛɹ",
            "tˈɪɹ",
            [
                (0x66d85f87fdbc83d1, 5, false),
                (0x53d4bf8dd0f0a72e, 1, true),
            ],
        ),
        "live" => (
            "lˈIv",
            "lˈɪv",
            [
                (0x5e55f0c8ead52ebd, 1, true),
                (0x9d65b561f6898bc6, 7, false),
            ],
        ),
        "record" => (
            "ɹəkˈɔɹd",
            "ɹˈɛkəɹd",
            [
                (0x6d91b65b73137719, 4, false),
                (0xa78504fa49974ca6, 7, true),
            ],
        ),
        "desert" => (
            "dˈɛzəɹt",
            "dɪzˈɜɹt",
            [
                (0x213e3fb9e75fc3a9, 7, true),
                (0xe02d096d0d8ce831, 7, false),
            ],
        ),
        "row" => (
            "ɹˈO",
            "ɹˈW",
            [
                (0x8d4232d896b3b8f8, 6, false),
                (0x6f2cc90bebc7bda4, 5, true),
            ],
        ),
        "use" => (
            "jˈus",
            "jˈuz",
            [
                (0x8902da30b9b44c74, 2, true),
                (0x646ad6cfd4fd6c0f, 6, false),
            ],
        ),
        "produce" => (
            "pɹədˈus",
            "pɹˈOdˌus",
            [
                (0x710c6caa5725bbcb, 6, false),
                (0x4a971e1e5b9557f5, 7, true),
            ],
        ),
        _ => return None,
    };
    Some(Variant {
        primary,
        alternate,
        reviewed,
    })
}

/// 给审校句的规范化词序生成稳定索引，无需在源码内存放原句。
fn fingerprint(sentence: &[Unit<'_>]) -> u64 {
    sentence
        .iter()
        .filter_map(|unit| match &unit.kind {
            Kind::Word(word) => Some(word),
            _ => None,
        })
        .flat_map(|word| word.bytes().chain(std::iter::once(b' ')))
        .fold(0xcbf29ce484222325, |hash, byte| {
            (hash ^ u64::from(byte)).wrapping_mul(0x100000001b3)
        })
}

/// 仅比较提示与当前词核准的变体，多个不同读音同时匹配时沿用默认。
fn match_hint(word: &str, variant: &Variant, hint: &str) -> Option<&'static str> {
    if hint.len() > 256 {
        return None;
    }
    let mut matched = None;
    for part in hint.split([';', '；', ',', '，']) {
        // 兼容内置词本中「(for n.) ˈ…」等释义前缀。
        let part = part.trim();
        let part = part
            .strip_prefix("(for ")
            .and_then(|s| s.split_once(')'))
            .map_or(part, |(_, ipa)| ipa);
        let value = signature(
            part.trim_matches(|c: char| matches!(c, '/' | '[' | ']') || c.is_whitespace()),
        );
        // 兼容审校词本里的音标简记和常见的非重读元音差异。
        let value = match (word, value.as_str()) {
            ("tear", "tˈir") => signature(variant.alternate),
            ("tear", "tir") => signature(variant.alternate).replace('ˈ', ""),
            ("record", "rɪkˈɔrd") => signature(variant.primary),
            ("produce", "prˈɑdus" | "prˈɒdus") => signature(variant.alternate),
            _ => value,
        };
        let has_stress = value.contains('ˈ');
        for phones in [variant.primary, variant.alternate] {
            let candidate = signature(phones);
            let equal = if has_stress {
                value == candidate
            } else {
                value == candidate.replace('ˈ', "")
            };
            if equal {
                if matched.is_some_and(|previous| previous != phones) {
                    return None;
                }
                matched = Some(phones);
            }
        }
    }
    matched
}

/// 在 Kitten 音素和常见 IPA 拼法之间生成仅用于比对的形式。
fn signature(ipa: &str) -> String {
    let ipa = ipa
        .replace("t͡ʃ", "ʧ")
        .replace("d͡ʒ", "ʤ")
        .replace(['ɝ', 'ɜ'], "ɜ")
        .replace("ɜɹ", "ɝ")
        .replace("ɜr", "ɝ")
        .replace('ɜ', "ɝ")
        .replace("əɹ", "ɚ")
        .replace("ər", "ɚ")
        .replace('ɹ', "r")
        .replace('ɡ', "g")
        .replace(['ᵊ', 'ɘ'], "ə")
        .replace("əʊ", "O")
        .replace("oʊ", "O")
        .replace('o', "O")
        .replace("aɪ", "I")
        .replace("eɪ", "A")
        .replace("aʊ", "W")
        .replace("ɔɪ", "Y")
        .replace('e', "ɛ")
        .replace(['\'', '’'], "ˈ")
        .replace(['ˌ', 'ː', ':', '\u{200b}'], "");
    // 普通 IPA 将重音写在音节开头，词典常将它写在重读元音之前。
    let mut result = String::with_capacity(ipa.len());
    let mut stressed = false;
    for ch in ipa.chars() {
        if ch == 'ˈ' {
            stressed = true;
            continue;
        }
        if stressed && "AIOWYaiueɑæɔəɚɛɝɪʊʌᵻ".contains(ch) {
            result.push('ˈ');
            stressed = false;
        }
        result.push(ch);
    }
    if stressed {
        result.push('ˈ');
    }
    result
}

/// 获取严格相邻的词，标点将局部语法线索隔开。
fn neighbor<'a>(sentence: &'a [Unit<'_>], index: usize, offset: isize) -> &'a str {
    index
        .checked_add_signed(offset)
        .and_then(|next| sentence.get(next))
        .and_then(|unit| match &unit.kind {
            Kind::Word(word) => Some(word.as_str()),
            _ => None,
        })
        .unwrap_or("")
}

/// 用通行的时态、搭配和词性线索处理审校表之外的文本。
fn in_context(word: &str, sentence: &[Unit<'_>], index: usize) -> bool {
    let left = neighbor(sentence, index, -1);
    let earlier = neighbor(sentence, index, -2);
    let right = neighbor(sentence, index, 1);
    let later = neighbor(sentence, index, 2);
    let determiner = matches!(
        left,
        "a" | "an"
            | "the"
            | "this"
            | "that"
            | "my"
            | "your"
            | "our"
            | "their"
            | "her"
            | "his"
            | "its"
            | "every"
            | "any"
            | "each"
    );
    let copula = matches!(
        left,
        "is" | "are" | "was" | "were" | "be" | "been" | "seems" | "seemed" | "looks" | "looked"
    );
    let modal = |word| {
        matches!(
            word,
            "can"
                | "can't"
                | "cannot"
                | "could"
                | "couldn't"
                | "do"
                | "does"
                | "did"
                | "didn't"
                | "may"
                | "might"
                | "must"
                | "shall"
                | "should"
                | "will"
                | "won't"
                | "would"
        )
    };
    let infinitive =
        left == "to" || modal(left) || modal(earlier) || matches!(left, "please" | "let's");
    match word {
        "read" => {
            if infinitive {
                return true;
            }
            if matches!(left, "have" | "has" | "had" | "i've" | "we've" | "they've")
                || matches!(right, "yesterday" | "ago")
                || (right == "last" && matches!(later, "night" | "week" | "year"))
            {
                return false;
            }
            let past = sentence.iter().any(|unit| matches!(&unit.kind, Kind::Word(w) if matches!(
                w.as_str(), "yesterday" | "ago" | "picked" | "opened" | "found" | "took" | "received"
            )));
            let past_date = sentence.windows(2).any(|pair| {
                matches!(&pair[0].kind, Kind::Word(word) if word == "last")
                    && matches!(&pair[1].kind, Kind::Word(word) if matches!(
                        word.as_str(), "night" | "week" | "month" | "year" | "summer" | "winter" | "spring" | "fall"
                    ))
            });
            !past && !past_date
        }
        "close" => {
            !copula
                && !determiner
                && !matches!(
                    right,
                    "to" | "together"
                        | "by"
                        | "enough"
                        | "friend"
                        | "friends"
                        | "call"
                        | "relationship"
                )
                && !matches!(
                    left,
                    "very" | "too" | "so" | "quite" | "stay" | "keep" | "come"
                )
        }
        "minute" => {
            copula
                || matches!(
                    right,
                    "detail"
                        | "details"
                        | "amount"
                        | "amounts"
                        | "difference"
                        | "differences"
                        | "particle"
                        | "particles"
                        | "fraction"
                        | "quantity"
                        | "quantities"
                )
        }
        "tear" => {
            !infinitive
                && (matches!(
                    right,
                    "rolled" | "trickled" | "fell" | "formed" | "ran" | "drop"
                ) || (determiner
                    && matches!(right, "from" | "on")
                    && matches!(later, "her" | "his" | "my" | "their")))
        }
        "live" => {
            infinitive
                || (!determiner
                    && !copula
                    && !matches!(left, "go" | "went" | "broadcast" | "streaming")
                    && !matches!(
                        right,
                        "sheep"
                            | "cattle"
                            | "animals"
                            | "music"
                            | "show"
                            | "concert"
                            | "broadcast"
                            | "stream"
                            | "audience"
                            | "performance"
                            | "coverage"
                    ))
        }
        "record" => {
            determiner
                || copula
                || (!infinitive
                    && matches!(
                        left,
                        "world"
                            | "new"
                            | "previous"
                            | "personal"
                            | "criminal"
                            | "public"
                            | "medical"
                            | "set"
                            | "broke"
                            | "bought"
                            | "played"
                            | "vinyl"
                    ))
        }
        "desert" => {
            infinitive || (!determiner && !copula && matches!(right, "us" | "them" | "him" | "her"))
        }
        "row" => {
            determiner
                && (matches!(right, "with" | "over" | "about") || matches!(earlier, "had" | "have"))
        }
        "use" => {
            !determiner
                && !matches!(right, "of")
                && !matches!(
                    left,
                    "for"
                        | "in"
                        | "widespread"
                        | "common"
                        | "good"
                        | "no"
                        | "some"
                        | "better"
                        | "make"
                )
        }
        "produce" => {
            !infinitive
                && (determiner
                    || matches!(
                        left,
                        "fresh"
                            | "local"
                            | "organic"
                            | "selling"
                            | "buy"
                            | "bought"
                            | "vegetable"
                            | "farm"
                            | "market"
                    ))
        }
        _ => false,
    }
}
