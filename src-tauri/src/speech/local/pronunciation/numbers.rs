//! 英文数字、金额、单位和序数的文本展开。

/// 十九以内的数有独立词形。
const SMALL: [&str; 20] = [
    "zero",
    "one",
    "two",
    "three",
    "four",
    "five",
    "six",
    "seven",
    "eight",
    "nine",
    "ten",
    "eleven",
    "twelve",
    "thirteen",
    "fourteen",
    "fifteen",
    "sixteen",
    "seventeen",
    "eighteen",
    "nineteen",
];

/// 二十及以上的整十数词。
const TENS: [&str; 10] = [
    "", "", "twenty", "thirty", "forty", "fifty", "sixty", "seventy", "eighty", "ninety",
];

/// 从大到小的三位一组量级。
const SCALES: [(u64, &str); 6] = [
    (1_000_000_000_000_000_000, "quintillion"),
    (1_000_000_000_000_000, "quadrillion"),
    (1_000_000_000_000, "trillion"),
    (1_000_000_000, "billion"),
    (1_000_000, "million"),
    (1_000, "thousand"),
];

/// 数值类别由书写形式和相邻词确定。
#[derive(Clone, Copy)]
pub(super) enum Reading {
    /// 普通基数。
    Cardinal,
    /// 可作年份的四位整数。
    Year,
    /// 日期或明确带后缀的序数。
    Ordinal,
}

/// 将英文写法的数字展开成词，小数点后逐位朗读以保留零。
pub(super) fn expand(text: &str, reading: Reading) -> Vec<&'static str> {
    let mut out = Vec::new();
    let mut number = text.replace(',', "");
    if number.starts_with(['-', '−', '+']) {
        out.push(if number.starts_with('+') {
            "plus"
        } else {
            "minus"
        });
        number.remove(0);
    }
    let (whole, fraction) = number.split_once('.').unwrap_or((&number, ""));
    let value = whole.parse::<u64>().ok();
    match value {
        Some(_) if whole.len() > 1 && whole.starts_with('0') => {
            digits(whole, &mut out);
            if matches!(reading, Reading::Ordinal) {
                make_ordinal(&mut out);
            }
        }
        Some(value) if matches!(reading, Reading::Year) && (1000..2100).contains(&value) => {
            year(value, &mut out);
        }
        Some(value) => {
            cardinal(value, &mut out);
            if matches!(reading, Reading::Ordinal) {
                make_ordinal(&mut out);
            }
        }
        None if whole.is_empty() => out.push("zero"),
        // 超出整数表示范围的编号仍按每一位完整朗读。
        None => {
            digits(whole, &mut out);
            if matches!(reading, Reading::Ordinal) {
                make_ordinal(&mut out);
            }
        }
    }
    if !fraction.is_empty() {
        out.push("point");
        digits(fraction, &mut out);
    }
    out
}

/// 检查序数后缀是否和末两位一致，保留普通数字与其后的词。
pub(super) fn ordinal_suffix(number: &str, suffix: &str) -> bool {
    let mut digits = number.bytes().filter(u8::is_ascii_digit).rev();
    let Some(last) = digits.next() else {
        return false;
    };
    let expected = match (digits.next(), last) {
        (Some(b'1'), _) => "th",
        (_, b'1') => "st",
        (_, b'2') => "nd",
        (_, b'3') => "rd",
        _ => "th",
    };
    suffix.eq_ignore_ascii_case(expected)
}

/// 只用真实量级词合成长整数，递归每次处理更小的组。
fn cardinal(mut value: u64, out: &mut Vec<&'static str>) {
    for (scale, name) in SCALES.into_iter().chain([(100, "hundred")]) {
        if value >= scale {
            cardinal(value / scale, out);
            out.push(name);
            value %= scale;
            if value == 0 {
                return;
            }
        }
    }
    if value >= 20 {
        out.push(TENS[(value / 10) as usize]);
        value %= 10;
        if value == 0 {
            return;
        }
    }
    out.push(SMALL[value as usize]);
}

/// 年份按世纪和末两位读，整千及二〇〇〇年代保留常见的读法。
fn year(value: u64, out: &mut Vec<&'static str>) {
    if value == 1000 || (2000..2010).contains(&value) {
        cardinal(value, out);
        return;
    }
    cardinal(value / 100, out);
    match value % 100 {
        0 => out.push("hundred"),
        rest @ 1..=9 => {
            out.push("oh");
            cardinal(rest, out);
        }
        rest => cardinal(rest, out),
    }
}

/// 依次唸出数字字符，适用于小数、邮编和其他保留位数的编号。
fn digits(number: &str, out: &mut Vec<&'static str>) {
    out.extend(number.bytes().map(|digit| SMALL[(digit - b'0') as usize]));
}

/// 只将数词末项改为序数，大量级复用固定词形。
fn make_ordinal(out: &mut [&'static str]) {
    if let Some(last) = out.last_mut() {
        *last = match *last {
            "zero" => "zeroth",
            "one" => "first",
            "two" => "second",
            "three" => "third",
            "four" => "fourth",
            "five" => "fifth",
            "six" => "sixth",
            "seven" => "seventh",
            "eight" => "eighth",
            "nine" => "ninth",
            "ten" => "tenth",
            "eleven" => "eleventh",
            "twelve" => "twelfth",
            "thirteen" => "thirteenth",
            "fourteen" => "fourteenth",
            "fifteen" => "fifteenth",
            "sixteen" => "sixteenth",
            "seventeen" => "seventeenth",
            "eighteen" => "eighteenth",
            "nineteen" => "nineteenth",
            "twenty" => "twentieth",
            "thirty" => "thirtieth",
            "forty" => "fortieth",
            "fifty" => "fiftieth",
            "sixty" => "sixtieth",
            "seventy" => "seventieth",
            "eighty" => "eightieth",
            "ninety" => "ninetieth",
            "hundred" => "hundredth",
            "thousand" => "thousandth",
            "million" => "millionth",
            "billion" => "billionth",
            "trillion" => "trillionth",
            "quadrillion" => "quadrillionth",
            "quintillion" => "quintillionth",
            other => other,
        };
    }
}
