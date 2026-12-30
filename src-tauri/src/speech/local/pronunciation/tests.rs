use std::fs;
use std::path::PathBuf;

use super::*;

/// 为局部行为测试生成最小的合法映射，不依赖发布包。
fn fixture(entries: &[(&str, &str)]) -> Pronunciation {
    let mut vocab = HashMap::from([('…', END_PAUSE_ID)]);
    for (index, ch) in " ,.!?;:—açtˈæpᵊl".chars().enumerate() {
        let id = i64::try_from(index).unwrap() + 20;
        vocab.insert(ch, id);
    }
    let dict: HashMap<_, _> = entries.iter().copied().collect();
    Pronunciation::new(
        &serde_json::to_vec(&dict).unwrap(),
        &serde_json::to_vec(&vocab).unwrap(),
    )
    .unwrap()
}

/// 解码模型音素用于断言，去除每段外部边界和固定的尾停顿。
fn decoded(pronunciation: &Pronunciation, segments: &[Vec<i64>]) -> Vec<String> {
    let reverse: HashMap<_, _> = pronunciation
        .vocab
        .iter()
        .map(|(&ch, &id)| (id, ch))
        .collect();
    segments
        .iter()
        .map(|ids| {
            assert_eq!(ids[0], BOUNDARY_ID);
            assert_eq!(ids[ids.len() - 2..], [END_PAUSE_ID, BOUNDARY_ID]);
            ids[1..ids.len() - 2].iter().map(|id| reverse[id]).collect()
        })
        .collect()
}

/// PH-05 验证缺词回退的成功、未判定和未安装分支。
#[test]
fn only_uses_fallback_after_a_dictionary_miss() {
    let pron = fixture(&[("pear", "p")]);
    let good = |word: &str| {
        assert_eq!(word, "apple");
        Some("ˈæpᵊl".to_owned())
    };
    let segments = pron.segments_with("pear apple", None, good).unwrap();
    assert_eq!(decoded(&pron, &segments), ["p ˈæpᵊl"]);
    assert!(pron
        .segments_with("pear apple", None, |_| None)
        .unwrap_err()
        .contains("apple"));
    assert!(pron
        .segments("pear apple", None)
        .unwrap_err()
        .contains("apple"));
    let blank = fixture(&[("pear", "p"), ("apple", "")]);
    assert_eq!(
        blank.segments_with("pear apple", None, good).unwrap(),
        segments
    );
}

/// PH-10/11 验证真实输出边界、语音行索引和完整词保留。
#[test]
fn segments_count_boundary_ids_and_prefer_sentence_over_clause() {
    let a = "a".repeat(251);
    let b = "a".repeat(252);
    let c = "a".repeat(253);
    let overflow = "a".repeat(508);
    let pron = fixture(&[("a", &a), ("b", &b), ("c", &c), ("overflow", &overflow)]);
    assert_eq!(pron.segments("a c.", None).unwrap()[0].len(), 509);
    assert_eq!(pron.segments("b c.", None).unwrap()[0].len(), 510);
    let split = pron.segments("c c.", None).unwrap();
    assert_eq!(decoded(&pron, &split), [c.clone(), format!("{c}.")]);
    for ids in &split {
        assert!((ids.len() - 1) < MAX_IDS);
    }
    let split = pron.segments("a. a, c.", None).unwrap();
    assert_eq!(
        decoded(&pron, &split),
        [format!("{a}."), format!("{a}, {c}.")]
    );
    assert_eq!(pron.segments("overflow", None).unwrap_err(), TOO_LONG);
    assert_eq!(
        pron.segments("a c. invalid", None).unwrap_err(),
        text::unknown("invalid")
    );
}

/// 模型词表不接受边界冲突和错误的结束停顿。
#[test]
fn rejects_a_mismatched_vocab() {
    assert!(Pronunciation::new(br#"{"a":"a"}"#, br#"{"a":0}"#).is_err());
    assert!(Pronunciation::new(br#"{"a":"a"}"#, br#"{"a":999}"#).is_err());
}

/// 独立测试和 Tauri 测试均可用同一环境变量传入真实资产根目录。
fn real_root() -> PathBuf {
    PathBuf::from(std::env::var_os("BEIDANCI_PHON_FIXTURES").expect("设置 BEIDANCI_PHON_FIXTURES"))
}

/// 读取真实 Kitten Pico INT4 发音资产。
fn real_pack(root: &std::path::Path) -> Pronunciation {
    let pack = crate::speech::tests::desktop_bundle(root).join("speech/pico-v1");
    Pronunciation::new(
        &fs::read(pack.join("dictionary.json")).unwrap(),
        &fs::read(pack.join("vocab.json")).unwrap(),
    )
    .unwrap()
}

/// 从已核对原文摘要的内置词库中取出有序样本。
fn corpus(root: &std::path::Path) -> Vec<String> {
    crate::speech::tests::speech_samples(root)
        .into_iter()
        .map(|(_, text)| text)
        .collect()
}

/// 定位例句的目标词音素，保留标点的检查交给完整序列测试。
fn has_phones(pron: &Pronunciation, segments: &[Vec<i64>], phones: &str) -> bool {
    decoded(pron, segments).iter().any(|segment| {
        segment
            .split_whitespace()
            .any(|word| word.trim_matches(['.', ',', '!', '?', ';', ':', '—', '…']) == phones)
    })
}

/// PH-01/02/03/04/09 检查真实样本及孤立词提示，顺序不影响消歧。
#[test]
#[ignore = "需设置 BEIDANCI_PHON_FIXTURES 为含真实词典、词表和语料的项目根目录"]
fn real_samples_and_reviewed_variants() {
    let root = real_root();
    let pron = real_pack(&root);
    let rows = corpus(&root);
    assert_eq!(rows.len(), 200);
    let mut ids = Vec::new();
    let mut failures = Vec::new();
    for (index, text) in rows.iter().enumerate() {
        let id = index + 1;
        match pron.segments(text, None) {
            Ok(segments) => {
                assert!(segments
                    .iter()
                    .all(|ids| (4..=MAX_IDS).contains(&ids.len())));
                ids.push(segments);
            }
            Err(error) => failures.push(format!("S{id:03} {error}")),
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    // 用真实字典再产生三组模型边界输入，供本机 ORT 复跑。
    let prefix = "apple ".repeat(84);
    let limits: Vec<_> = ["a.", "I.", "an."]
        .into_iter()
        .map(|tail| pron.segments(&format!("{prefix}{tail}"), None).unwrap())
        .collect();
    let lengths: Vec<_> = limits
        .iter()
        .map(|segments| segments.iter().map(Vec::len).collect::<Vec<_>>())
        .collect();
    assert_eq!(lengths, [vec![509], vec![510], vec![506, 7]]);
    assert_eq!(decoded(&pron, &limits[2])[1], "ˈæn.");
    if let Some(path) = std::env::var_os("BEIDANCI_PHON_TRACE") {
        let trace = serde_json::json!({"samples": ids, "limits": limits});
        fs::write(path, serde_json::to_vec(&trace).unwrap()).unwrap();
    }

    let contrasts = [
        ("read", "ɹˈid", "ɹˈɛd", "/riːd/"),
        ("close", "klˈOz", "klˈOs", "/kloʊz/"),
        ("minute", "mInˈut", "mˈɪnət", "/maɪˈnuːt/"),
        ("tear", "tˈɛɹ", "tˈɪɹ", "(for n.) ˈtir"),
        ("live", "lˈɪv", "lˈIv", "/lɪv/"),
        ("record", "ɹəkˈɔɹd", "ɹˈɛkəɹd", "/ˈrɛkɚd/"),
        (
            "desert",
            "d\u{026a}z\u{02c8}\u{025c}\u{0279}t",
            "d\u{02c8}\u{025b}z\u{0259}\u{0279}t",
            "/dɪˈzɝt/",
        ),
        ("row", "ɹˈO", "ɹˈW", "/raʊ/"),
        ("use", "jˈuz", "jˈus", "/juz/"),
        ("produce", "pɹədˈus", "pɹˈOdˌus", "/ˈproʊˌduːs/"),
    ];
    for group in (0..contrasts.len()).chain((0..contrasts.len()).rev()) {
        let (word, first, second, hint) = contrasts[group];
        let base = 110 + group * 3;
        assert_eq!(rows[base], word);
        let order = if group % 2 == 0 { [1, 2] } else { [2, 1] };
        for offset in order {
            let segments = pron.segments(&rows[base + offset], Some(hint)).unwrap();
            let expected = if offset == 1 { first } else { second };
            assert!(
                has_phones(&pron, &segments, expected),
                "{word}: {:?}",
                decoded(&pron, &segments)
            );
            assert_eq!(segments, ids[base + offset]);
        }
        let default = pron.segments(word, None).unwrap();
        assert!(has_phones(&pron, &default, &pron.dictionary[word]));
        assert_eq!(default, pron.segments(word, Some("unknown /ˈz/")).unwrap());
        let alternate = if first == pron.dictionary[word] {
            second
        } else {
            first
        };
        assert!(
            has_phones(&pron, &pron.segments(word, Some(hint)).unwrap(), alternate),
            "{word} {hint}"
        );
    }

    assert!(has_phones(&pron, &ids[148], "ɹˈid"));
    assert!(has_phones(&pron, &ids[182], "sˈɪstəmətˌIz"));
    assert!(has_phones(&pron, &ids[184], "tɹˈIləbˌIt"));
    assert_eq!(pron.segments("  APPLE \n", None).unwrap(), ids[0]);
    assert_eq!(pron.segments("on foot", None).unwrap(), ids[140]);
    assert!(has_phones(
        &pron,
        &pron.segments("I read it yesterday.", None).unwrap(),
        "ɹˈɛd"
    ));
    assert!(has_phones(
        &pron,
        &pron.segments("Did you read it yesterday?", None).unwrap(),
        "ɹˈid"
    ));
    assert!(has_phones(
        &pron,
        &pron.segments("A fresh produce stall.", None).unwrap(),
        "pɹˈOdˌus"
    ));
    assert!(pron
        .segments("green sunflower zzzzqxwv", None)
        .unwrap_err()
        .contains("zzzzqxwv"));
}

/// 将规范化数字和缩写呈现成可断言的词序列。
fn normalized(text: &str) -> String {
    text::normalize(text)
        .unwrap()
        .into_iter()
        .map(|unit| match unit.kind {
            Kind::Word(word) => word,
            Kind::Letter(letter, possessive) => format!(
                "{}{}",
                letter.to_ascii_uppercase(),
                if possessive { "'s" } else { "" }
            ),
            Kind::Pause(ch) => ch.to_string(),
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// PH-06/07/08 在原始样本上核对书写形式和展开语义。
#[test]
#[ignore = "需设置 BEIDANCI_PHON_FIXTURES 为含真实词典、词表和语料的项目根目录"]
fn real_numbers_and_abbreviations() {
    let root = real_root();
    let pron = real_pack(&root);
    let rows = corpus(&root);
    for (id, expected) in [
        (184, "doctor koufman"),
        (
            189,
            "A twelve spy plane from a nineteen sixty three crash site",
        ),
        (190, "four nil down"),
        (191, "thirty five millimeters"),
        (192, "forty percent"),
        (193, "two point five billion"),
        (194, "july fifth ."),
        (195, "U S policy"),
        (196, "E E G ."),
        (197, "X M L namespaces"),
        (198, "incessantly — especially"),
        (200, "N F L's tampa"),
        (200, "one point zero eight billion dollars ."),
    ] {
        let text = &rows[id - 1];
        let words = normalized(text);
        assert!(words.contains(expected), "S{id} {words}");
        let output = pron.segments(text, None).unwrap();
        assert_eq!(
            pron.segments(&text.replace('’', "'"), None).unwrap(),
            output
        );
    }
    for (text, expected) in [
        ("3.05%", "three point zero five percent"),
        (
            "1,963 people",
            "one thousand nine hundred sixty three people",
        ),
        (
            "A-12, 4-7 and -5.5 km",
            "A twelve , four to seven and minus five point five kilometers",
        ),
        ("July 24th", "july twenty fourth"),
        ("1,000th", "one thousandth"),
        ("−5–2", "minus five to two"),
        ("Mr. Smith paid $1.", "mister smith paid one dollar ."),
        ("1, 2.", "one , two ."),
        ("We have 10% more.", "we have ten percent more ."),
        ("U.S. We moved.", "U S . we moved ."),
        ("a high-definition TV", "a high-definition T V"),
    ] {
        assert_eq!(normalized(text), expected);
        pron.segments(text, None)
            .unwrap_or_else(|error| panic!("{text} {error}"));
    }
}

/// 校验词书中释义、货币和缩写的展开，并确认未知输入仍明确报错。
#[test]
fn book_notation_preserves_words_and_pauses() {
    for (input, expected) in [
        (
            "Toby would have liked to inquire further (= ask more questions).",
            "toby would have liked to inquire further , ask more questions .",
        ),
        (
            "The actress was guest of honour ( = the most important guest (here)) at the launch.",
            "the actress was guest of honour , the most important guest here , at the launch .",
        ),
        (
            "Jim was eighteen (= 18 years old).",
            "jim was eighteen , eighteen years old .",
        ),
        (
            "take notes (= write, then review); read.",
            "take notes , write , then review ; read .",
        ),
        (
            "£1 and £25.50.",
            "one pound and twenty five point five zero pounds .",
        ),
        (
            "£1,094 and £2 million",
            "one thousand ninety four pounds and two million pounds",
        ),
        (
            "Mr Smith and Dr Lee met Ms Jones.",
            "mister smith and doctor lee met miz jones .",
        ),
        (
            "Mrs Smith met Prof Jones.",
            "missus smith met professor jones .",
        ),
        ("give sth to sb", "give something to somebody"),
        ("stress sb. out", "stress somebody out"),
        ("drive sb.mad", "drive somebody mad"),
        ("take sb.’s place", "take somebody's place"),
        ("£35m.", "thirty five million pounds ."),
        ("St. Louis", "saint louis"),
        ("GDP lcd tv's CD html", "G D P L C D T V's C D H T M L"),
        ("let us go", "let us go"),
    ] {
        assert_eq!(normalized(input), expected, "{input}");
    }
    for input in ["x = y", "£", "(= invented) x = y"] {
        assert!(text::normalize(input).is_err(), "{input}");
    }
    assert_eq!(normalized("turn onto Main Dr"), "turn onto main dr");
    assert_eq!(normalized("Wall St Journal"), "wall st journal");
}

/// 使用真实词典验证拼写变体复用词音，未审校的词仍报错。
#[test]
#[ignore = "需设置 BEIDANCI_PHON_FIXTURES 为含真实词典、词表和语料的项目根目录"]
fn real_book_coverage_regressions() {
    let pron = real_pack(&real_root());
    for (input, expected) in [
        (
            "guest of honour (= the most important guest) at the launch.",
            "guest of honour, the most important guest, at the launch.",
        ),
        (
            "the price is £25.50.",
            "the price is twenty five point five zero pounds.",
        ),
        ("Mr Smith paid £1.", "mister smith paid one pound."),
        ("give sth to sb.", "give something to somebody."),
        ("offences", "offenses"),
        ("favourable", "favorable"),
        ("tumours", "tumors"),
        ("flavouring", "flavoring"),
        ("colourful", "colorful"),
        ("analyse", "analyze"),
        ("sulphuric", "sulfuric"),
        ("authorised", "authorized"),
        ("chilli", "chili"),
    ] {
        assert_eq!(
            pron.segments(input, None)
                .unwrap_or_else(|err| panic!("{input}: {err}")),
            pron.segments(expected, None).unwrap(),
            "{input}",
        );
    }
    assert!(has_phones(
        &pron,
        &pron.segments("Ms Jones", None).unwrap(),
        "mˈɪz"
    ));
    assert!(pron.segments("zzzzqxwv", None).is_err());
}

/// PH-12 扫描全部内置条目，输出未覆盖项的源位置和原因。
#[test]
#[ignore = "需设置 BEIDANCI_PHON_FIXTURES 并准备 dist/books 的完整构建"]
fn real_book_coverage() {
    use std::io::Write;

    let root = real_root();
    let pron = real_pack(&root);
    let mut books: Vec<_> = fs::read_dir(root.join("dist/books"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "json"))
        .collect();
    books.sort_unstable();
    assert_eq!(books.len(), 81);
    let mut report = std::env::var_os("BEIDANCI_PHON_COVERAGE")
        .map(|path| std::io::BufWriter::new(fs::File::create(path).unwrap()));
    let mut counts = [[0, 0]; 3];
    for book in books {
        let rows: Vec<serde_json::Value> =
            serde_json::from_slice(&fs::read(&book).unwrap()).unwrap();
        for (i, row) in rows.iter().enumerate() {
            let word = row["word"].as_str().unwrap();
            let hint = row["phonetic"].as_str();
            let mut inputs = vec![(0, "word".to_owned(), word, hint)];
            for (kind, collection) in ["phrases", "sentences"].into_iter().enumerate() {
                for (j, item) in row[collection].as_array().unwrap().iter().enumerate() {
                    if let Some(text) = item["en"].as_str().filter(|text| !text.trim().is_empty()) {
                        inputs.push((kind + 1, format!("{collection}/{j}/en"), text, None));
                    }
                }
            }
            for (kind, field, text, hint) in inputs {
                counts[kind][0] += 1;
                if let Err(reason) = pron.segments(text, hint) {
                    counts[kind][1] += 1;
                    if let Some(report) = report.as_mut() {
                        let location = format!(
                            "{}#/{i}/{field}",
                            book.file_name().unwrap().to_string_lossy()
                        );
                        let row = serde_json::json!({"location": location, "reason": reason});
                        writeln!(report, "{row}").unwrap();
                    }
                }
            }
        }
    }
    if let Some(report) = report.as_mut() {
        report.flush().unwrap();
    }
    println!(
        "内置库（总数、不可朗读）词头 {:?}，短语 {:?}，例句 {:?}",
        counts[0], counts[1], counts[2]
    );
}

/// 相同实词、音标和语境通过内置结构、JSON 和 JSONL 读取后结果一致。
#[test]
#[ignore = "需设置 BEIDANCI_PHON_FIXTURES 并准备 dist/books 的完整构建"]
fn real_json_and_jsonl_keep_pronunciation() {
    let root = real_root();
    let pron = real_pack(&root);
    let book: Vec<serde_json::Value> =
        serde_json::from_slice(&fs::read(root.join("dist/books/CET4_2.json")).unwrap()).unwrap();
    let row = book[3084].clone();
    let json = serde_json::to_string(&[&row]).unwrap();
    let jsonl = serde_json::to_string(&row).unwrap() + "\n";
    let from_json: Vec<serde_json::Value> = serde_json::from_str(&json).unwrap();
    let from_jsonl = serde_json::from_str(jsonl.lines().next().unwrap()).unwrap();
    let reference = |entry: &serde_json::Value| {
        let head = pron
            .segments(entry["word"].as_str().unwrap(), entry["phonetic"].as_str())
            .unwrap();
        let sentences = entry["sentences"].as_array().unwrap()[..2]
            .iter()
            .map(|sentence| {
                pron.segments(sentence["en"].as_str().unwrap(), None)
                    .unwrap()
            })
            .collect::<Vec<_>>();
        (head, sentences)
    };
    assert_eq!(reference(&row), reference(&from_json[0]));
    assert_eq!(reference(&row), reference(&from_jsonl));
    assert_eq!(row, from_json[0]);
    assert_eq!(row, from_jsonl);
}
