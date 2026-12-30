//! 将文本划分为可朗读的词、明确的字母简称和停顿。

use super::numbers::{self, Reading};

/// 朗读单元保留原文本片段，便于提示具体的缺词位置。
pub(super) struct Unit<'a> {
    /// 元素对应的原文，展开的数词共用同一来源。
    pub(super) source: &'a str,
    /// 本地发音或分段所需的语义。
    pub(super) kind: Kind,
}

/// 区分词典查找、明确的拼字与标点。
pub(super) enum Kind {
    /// 已统一大小写和撇号的待查词。
    Word(String),
    /// 明确的字母读法，可附所有格词尾。
    Letter(char, bool),
    /// 使用模型对应标点表示停顿。
    Pause(char),
}

/// 文本扫描阶段保留原貌，数字和缩写在归并大小写之前识别。
enum Token<'a> {
    /// 原文单词，可包含撇号或连字符。
    Word(&'a str),
    /// 带点号的拼字缩写，例如 U.S.。
    Initials(&'a str),
    /// 有固定展开式的头衔、占位词或连接符。
    Expansion(&'a str, &'static str),
    /// 型号中的单个字母，例如 A-12。
    Code(&'a str),
    /// 原文数字，可以带币符、序数后缀或比分分隔符。
    Number(&'a str),
    /// 可紧跟数字的百分号。
    Percent(&'a str),
    /// 标点在语义记号识别之后处理。
    Pause(&'a str, char),
}

/// 执行分词和有上下文的展开，保留词序及标点。
pub(super) fn normalize(text: &str) -> Result<Vec<Unit<'_>>, String> {
    let tokens = tokenize(text)?;
    let mut out = Vec::with_capacity(tokens.len());
    let mut index = 0;
    while let Some(token) = tokens.get(index) {
        match *token {
            Token::Word(source) => {
                let spelling = fold_word(source);
                let (stem, possessive) = spelling
                    .strip_suffix("'s")
                    .map_or((spelling.as_str(), false), |stem| (stem, true));
                // 这些缩写在词书中也常用小写；其余仍要求大写以免误读 us 等普通词。
                if matches!(stem, "cd" | "gdp" | "html" | "lcd" | "pc" | "tv")
                    || matches!(
                        stem,
                        "eeg"
                            | "xml"
                            | "nfl"
                            | "usa"
                            | "uk"
                            | "us"
                            | "fbi"
                            | "cia"
                            | "http"
                            | "https"
                            | "usb"
                            | "cpu"
                            | "gpu"
                            | "ai"
                    ) && source
                        .chars()
                        .take(stem.len())
                        .all(|c| c.is_ascii_uppercase())
                {
                    push_letters(&mut out, source, stem, possessive);
                } else {
                    out.push(Unit {
                        source,
                        kind: Kind::Word(spelling),
                    });
                }
            }
            Token::Initials(source) => {
                let spelling = fold_word(source);
                let (stem, possessive) = spelling
                    .strip_suffix("'s")
                    .map_or((spelling.as_str(), false), |stem| (stem, true));
                match stem {
                    "e.g." | "e.g" => push_words(&mut out, source, ["for", "example"]),
                    "i.e." | "i.e" => push_words(&mut out, source, ["that", "is"]),
                    _ => push_letters(&mut out, source, stem, possessive),
                }
                // 缩写的末点兼作整句句号时，仍要给模型保留句间停顿。
                if source.ends_with('.')
                    && matches!(
                        tokens.get(index + 1),
                        None | Some(Token::Word(
                            "I" | "We" | "You" | "He" | "She" | "They" | "It" | "There"
                        ))
                    )
                {
                    out.push(Unit {
                        source,
                        kind: Kind::Pause('.'),
                    });
                }
            }
            Token::Expansion(source, name) => push_words(&mut out, source, [name]),
            Token::Code(source) => push_letters(&mut out, source, source, false),
            Token::Number(source) => index += expand_number(&tokens, index, source, &mut out),
            Token::Percent(source) => return Err(unknown(source)),
            Token::Pause(source, pause) => out.push(Unit {
                source,
                kind: Kind::Pause(pause),
            }),
        }
        index += 1;
    }
    Ok(out)
}

/// 报告原文中的不可朗读项，超长内容只展示前缀。
pub(super) fn unknown(source: &str) -> String {
    let excerpt: String = source.chars().take(32).collect();
    format!("暂时无法确定这个词的读音：{excerpt}")
}

/// 将相邻词、数字、明确缩写和标点扫描为保留原位置的片段。
fn tokenize(mut rest: &str) -> Result<Vec<Token<'_>>, String> {
    let mut out = Vec::new();
    let mut gloss_depth = 0;
    while let Some(first) = rest.chars().next() {
        if first.is_whitespace() {
            rest = rest.trim_start();
            continue;
        }
        let (token, len) = if let Some(len) = number_len(rest) {
            (Token::Number(&rest[..len]), len)
        } else if first.is_alphabetic() {
            scan_word(rest)
        } else if rest.starts_with("...") {
            (Token::Pause(&rest[..3], '…'), 3)
        } else {
            let len = first.len_utf8();
            let source = &rest[..len];
            let token = match first {
                '%' | '％' => Token::Percent(source),
                '.' | '!' | '?' | ',' | ';' | ':' | '—' | '…' => Token::Pause(source, first),
                '-' | '–' | '‑' => Token::Pause(source, '—'),
                '&' => Token::Expansion(source, "and"),
                '/' | '\\' => Token::Pause(source, ','),
                '(' => {
                    let after_open = &rest[len..];
                    if let Some(gloss) = after_open
                        .trim_start()
                        .strip_prefix('=')
                        .map(str::trim_start)
                        .filter(|gloss| gloss.starts_with(char::is_alphanumeric))
                    {
                        // 词书用「(=」引出同义释义，保留正文，以分句停顿隔开。
                        gloss_depth += 1;
                        if !out.is_empty() && !matches!(out.last(), Some(Token::Pause(..))) {
                            out.push(Token::Pause(&rest[..rest.len() - gloss.len()], ','));
                        }
                        rest = gloss;
                        continue;
                    }
                    if gloss_depth != 0 {
                        gloss_depth += 1;
                    }
                    rest = after_open;
                    continue;
                }
                ')' if gloss_depth != 0 => {
                    gloss_depth -= 1;
                    let after_close = &rest[len..];
                    // 释义内的嵌套括号不结束释义，后续已有标点时直接使用原标点。
                    let next = after_close.trim_start_matches(|ch: char| {
                        ch.is_whitespace() || matches!(ch, ')' | ']' | '"' | '”' | '’')
                    });
                    if gloss_depth == 0
                        && !next.is_empty()
                        && !next.starts_with([
                            '.', '!', '?', ',', ';', ':', '—', '…', '-', '–', '‑', '/', '\\',
                        ])
                        && !matches!(out.last(), Some(Token::Pause(..)))
                    {
                        out.push(Token::Pause(source, ','));
                    }
                    rest = after_close;
                    continue;
                }
                '"' | '“' | '”' | '\'' | '‘' | '’' | ')' | '[' | ']' => {
                    // 引号和括号只界定书面范围，内部词序和标点继续保留。
                    rest = &rest[len..];
                    continue;
                }
                _ => return Err(unknown(source)),
            };
            (token, len)
        };
        out.push(token);
        rest = &rest[len..];
    }
    Ok(out)
}

/// 先识别点号缩写、头衔和型号，再扫描普通单词。
fn scan_word(text: &str) -> (Token<'_>, usize) {
    if let Some(len) = initials_len(text) {
        return (Token::Initials(&text[..len]), len);
    }
    let mut len = text.chars().next().unwrap().len_utf8();
    let mut rest = &text[len..];
    if text.as_bytes()[0].is_ascii_uppercase() {
        if let Some(number) = rest.strip_prefix('-').filter(|s| starts_with_digit(s)) {
            return (Token::Code(&text[..len]), text.len() - number.len());
        }
    }
    while let Some(ch) = rest.chars().next() {
        let after = &rest[ch.len_utf8()..];
        let joins_word =
            matches!(ch, '\'' | '’' | '‘' | '-' | '‑') && after.starts_with(char::is_alphabetic);
        if !ch.is_alphabetic() && !is_combining_accent(ch) && !joins_word {
            break;
        }
        len += ch.len_utf8();
        rest = after;
    }
    let word = &text[..len];
    if let Some((expansion, extra)) = placeholder(word, rest) {
        let end = len + extra;
        return (Token::Expansion(&text[..end], expansion), end);
    }

    let dotted = rest.starts_with('.');
    if word == "St" && follows_saint_name(rest.strip_prefix('.').unwrap_or(rest)) {
        let end = len + usize::from(dotted);
        return (Token::Expansion(&text[..end], "saint"), end);
    }
    // 无点号的英式称谓只在首字母大写的人名之前展开，避免误读其他缩写。
    if dotted
        || (matches!(word, "Dr" | "Mr" | "Mrs" | "Ms" | "Prof")
            && rest.starts_with(char::is_whitespace)
            && rest.trim_start().starts_with(char::is_uppercase))
    {
        let title = match word.to_ascii_lowercase().as_str() {
            "dr" => Some("doctor"),
            "mr" => Some("mister"),
            "mrs" => Some("missus"),
            "ms" => Some("miz"),
            "prof" => Some("professor"),
            _ => None,
        };
        if let Some(expansion) = title {
            let end = len + usize::from(dotted);
            return (Token::Expansion(&text[..end], expansion), end);
        }
    }
    (Token::Word(word), len)
}

/// 展开词书占位词及所有格，仅在短语内部消耗缩写点。
fn placeholder(word: &str, rest: &str) -> Option<(&'static str, usize)> {
    let (plain, possessive, ending) = if let Some(ending) = word.strip_prefix("sb") {
        ("somebody", "somebody's", ending)
    } else if let Some(ending) = word.strip_prefix("sth") {
        ("something", "something's", ending)
    } else {
        return None;
    };
    if !ending.is_empty() {
        return matches!(ending.strip_prefix(['\'', '’', '‘']), Some("s" | "S"))
            .then_some((possessive, 0));
    }
    let Some(tail) = rest.strip_prefix('.') else {
        return Some((plain, 0));
    };
    // 兼容词书的 sb.’s，缩写点紧连后续小写词时也不产生句子停顿。
    if let Some(after) = tail
        .strip_prefix(['\'', '’', '‘'])
        .and_then(|suffix| suffix.strip_prefix(['s', 'S']))
        .filter(|after| !after.starts_with(char::is_alphabetic))
    {
        return Some((possessive, rest.len() - after.len()));
    }
    Some((
        plain,
        usize::from(tail.trim_start().starts_with(char::is_lowercase)),
    ))
}

/// St 在审校过的人名和地名前读作 saint，避免将街道缩写误读为头衔。
fn follows_saint_name(rest: &str) -> bool {
    rest.starts_with(char::is_whitespace)
        && matches!(
            rest.trim_start()
                .split(|ch: char| !ch.is_alphabetic())
                .next(),
            Some(
                "Antoine"
                    | "Bartholomew"
                    | "Charles"
                    | "Francis"
                    | "Genevieve"
                    | "George"
                    | "Helena"
                    | "John"
                    | "Lawrence"
                    | "Louis"
                    | "Luke"
                    | "Mark"
                    | "Martin"
                    | "Mary"
                    | "Pancras"
                    | "Patrick"
                    | "Paul"
                    | "Peter"
                    | "Petersburg"
                    | "Saviour"
                    | "Stephen"
                    | "Swithin"
                    | "Valentine"
            )
        )
}

/// 至少两段单字母点号才按拼字处理，句末点号不会被误作小数点。
fn initials_len(text: &str) -> Option<usize> {
    let bytes = text.as_bytes();
    let mut len = 0;
    while bytes.get(len).is_some_and(u8::is_ascii_alphabetic) && bytes.get(len + 1) == Some(&b'.') {
        len += 2;
    }
    if len == 0 {
        return None;
    }
    if bytes.get(len).is_some_and(u8::is_ascii_alphabetic)
        && !bytes.get(len + 1).is_some_and(u8::is_ascii_alphabetic)
    {
        len += 1;
    }
    if len < 3 || text[len..].starts_with(char::is_alphabetic) {
        return None;
    }
    for ending in ["'s", "’s", "‘s", "'S", "’S", "‘S"] {
        if text[len..].starts_with(ending) {
            len += ending.len();
            break;
        }
    }
    Some(len)
}

/// 确认字符串以 ASCII 数字开头。
fn starts_with_digit(text: &str) -> bool {
    text.as_bytes().first().is_some_and(u8::is_ascii_digit)
}

/// 数字允许明确的币符、符号、小数、比分及正确的序数后缀。
fn number_len(text: &str) -> Option<usize> {
    let mut rest = text.strip_prefix(['$', '£']).unwrap_or(text);
    rest = rest.strip_prefix(['-', '−', '+']).unwrap_or(rest);
    let len = decimal_len(rest)?;
    let suffix = &rest[len..];
    let digits = &rest[..len];
    let extra = if !digits.contains('.') {
        if let Some(tail) = suffix
            .strip_prefix(['-', '–'])
            .filter(|s| !digits.contains(',') && starts_with_digit(s))
        {
            suffix.len() - tail.len() + tail.bytes().take_while(u8::is_ascii_digit).count()
        } else {
            suffix
                .get(..2)
                .filter(|s| {
                    numbers::ordinal_suffix(digits, s)
                        && !suffix[2..].starts_with(char::is_alphabetic)
                })
                .map_or(0, str::len)
        }
    } else {
        0
    };
    Some(text.len() - rest.len() + len + extra)
}

/// 逗号仅在三位千分组内结合，点号仅在有小数位时结合。
fn decimal_len(text: &str) -> Option<usize> {
    let mut len = text.bytes().take_while(u8::is_ascii_digit).count();
    if (1..=3).contains(&len) {
        while let Some(tail) = text[len..].strip_prefix(',') {
            let count = tail.bytes().take_while(u8::is_ascii_digit).count();
            if count != 3 {
                break;
            }
            len += 4;
        }
    }
    if let Some(tail) = text[len..].strip_prefix('.') {
        let fraction = tail.bytes().take_while(u8::is_ascii_digit).count();
        if fraction > 0 {
            len += 1 + fraction;
        }
    }
    (len > 0).then_some(len)
}

/// 展开单个数字，返回额外消耗的标记数。
fn expand_number<'a>(
    tokens: &[Token<'a>],
    index: usize,
    source: &'a str,
    out: &mut Vec<Unit<'a>>,
) -> usize {
    let (currency, number) = if let Some(number) = source.strip_prefix('$') {
        (Some(("dollar", "dollars")), number)
    } else if let Some(number) = source.strip_prefix('£') {
        (Some(("pound", "pounds")), number)
    } else {
        (None, source)
    };
    let next = tokens.get(index + 1);
    let next_word = next.and_then(|token| match token {
        Token::Word(word) => Some(word.to_ascii_lowercase()),
        _ => None,
    });
    let unit = next_word.as_deref().and_then(unit_names);
    let percentage = matches!(next, Some(Token::Percent(_)));
    let scale = next_word.as_deref().and_then(|word| match word {
        "hundred" => Some("hundred"),
        "thousand" => Some("thousand"),
        "million" => Some("million"),
        // 英镑金额中的 m 是百万；其他位置仍按原计量单位规则处理。
        "m" if currency == Some(("pound", "pounds")) => Some("million"),
        "billion" => Some("billion"),
        "trillion" => Some("trillion"),
        _ => None,
    });

    let (number, reading) =
        if let Some(suffix) = number.as_bytes().iter().position(u8::is_ascii_alphabetic) {
            (&number[..suffix], Reading::Ordinal)
        } else if currency.is_none()
            && !percentage
            && unit.is_none()
            && scale.is_none()
            && is_year(tokens, index, number)
        {
            (number, Reading::Year)
        } else {
            (number, Reading::Cardinal)
        };
    if let Some((offset, separator)) = number
        .char_indices()
        .skip(1)
        .find(|(_, ch)| matches!(ch, '-' | '–'))
    {
        let (left, right) = (&number[..offset], &number[offset + separator.len_utf8()..]);
        push_words(out, source, numbers::expand(left, Reading::Cardinal));
        // 带比分上下文时用「零分」读法，其余连字符数字读作区间。
        let score = matches!(next_word.as_deref(), Some("down" | "up" | "lead" | "win" | "victory" | "loss"))
            || tokens.get(..index).into_iter().flatten().rev().take(5).any(|token| {
                matches!(token, Token::Word(word) if matches!(word.to_ascii_lowercase().as_str(), "won" | "beat" | "lost" | "score" | "scored"))
            });
        if !score {
            push_words(out, source, ["to"]);
        }
        if score && right == "0" {
            push_words(out, source, ["nil"]);
        } else {
            push_words(out, source, numbers::expand(right, Reading::Cardinal));
        }
    } else {
        push_words(out, source, numbers::expand(number, reading));
    }

    let singular = number == "1";
    if let Some((one, many)) = currency {
        if let Some(scale) = scale {
            push_words(out, source, [scale, many]);
            return 1;
        }
        push_words(out, source, [if singular { one } else { many }]);
    } else if percentage {
        push_words(out, source, ["percent"]);
        return 1;
    } else if let Some((one, many)) = unit {
        push_words(out, source, [if singular { one } else { many }]);
        return 1;
    }
    0
}

/// 仅在年代表达常见的位置启用年份读法，计量和金额在调用方优先识别。
fn is_year(tokens: &[Token<'_>], index: usize, text: &str) -> bool {
    if text.len() != 4 || !text.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    let year = text.parse::<u16>().unwrap_or_default();
    let previous = index.checked_sub(1).and_then(|i| tokens.get(i));
    matches!(previous, Some(Token::Word(word)) if
        matches!(word.to_ascii_lowercase().as_str(),
            "in" | "since" | "during" | "by" | "until" | "from" | "circa" | "year" | "around")
        || ((1800..2100).contains(&year) && matches!(word.to_ascii_lowercase().as_str(), "a" | "the")))
        && (1000..2100).contains(&year)
}

/// 仅在数字后把明确的计量简写展开成完整单位。
fn unit_names(unit: &str) -> Option<(&'static str, &'static str)> {
    match unit {
        "mm" => Some(("millimeter", "millimeters")),
        "cm" => Some(("centimeter", "centimeters")),
        "km" => Some(("kilometer", "kilometers")),
        "m" => Some(("meter", "meters")),
        "mg" => Some(("milligram", "milligrams")),
        "g" => Some(("gram", "grams")),
        "kg" => Some(("kilogram", "kilograms")),
        "ml" => Some(("milliliter", "milliliters")),
        "hz" => Some(("hertz", "hertz")),
        "khz" => Some(("kilohertz", "kilohertz")),
        "mph" => Some(("mile per hour", "miles per hour")),
        _ => None,
    }
}

/// 追加已展开的单词；含多词的单位仍保留内部词边界。
fn push_words<'a>(
    out: &mut Vec<Unit<'a>>,
    source: &'a str,
    words: impl IntoIterator<Item = &'static str>,
) {
    out.extend(
        words
            .into_iter()
            .flat_map(str::split_ascii_whitespace)
            .map(|word| Unit {
                source,
                kind: Kind::Word(word.to_owned()),
            }),
    );
}

/// 仅对明确的缩写逐字母读，所有格附在最后一个字母。
fn push_letters<'a>(out: &mut Vec<Unit<'a>>, source: &'a str, stem: &str, possessive: bool) {
    let letters = stem.chars().filter(char::is_ascii_alphabetic);
    let last = letters.clone().count().saturating_sub(1);
    out.extend(letters.enumerate().map(|(index, ch)| Unit {
        source,
        kind: Kind::Letter(ch.to_ascii_lowercase(), possessive && index == last),
    }));
}

/// 处理字体变体和常见拉丁附标，其余字符留给词典或受控语音错误。
fn fold_word(word: &str) -> String {
    let mut result = String::with_capacity(word.len());
    for ch in word.chars().flat_map(char::to_lowercase) {
        let folded = match ch {
            '’' | '‘' => "'",
            '‑' => "-",
            'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ā' => "a",
            'ç' | 'ć' | 'č' => "c",
            'è' | 'é' | 'ê' | 'ë' | 'ē' => "e",
            'ì' | 'í' | 'î' | 'ï' | 'ī' => "i",
            'ñ' | 'ń' => "n",
            'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'ō' => "o",
            'ù' | 'ú' | 'û' | 'ü' | 'ū' => "u",
            'ý' | 'ÿ' => "y",
            'æ' => "ae",
            'œ' => "oe",
            'ß' => "ss",
            'ł' => "l",
            _ if is_combining_accent(ch) => continue,
            _ => {
                result.push(ch);
                continue;
            }
        };
        result.push_str(folded);
    }
    result
}

/// 未组合的拉丁附标与预组合字符采用同一处理方式。
fn is_combining_accent(ch: char) -> bool {
    matches!(ch, '\u{0300}'..='\u{036f}')
}
