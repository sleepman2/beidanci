use super::*;

/// 测试只用可识别的假 MP3 标头。
const FAKE_MP3: &[u8] = b"ID3\x04\0\0\0\0\0\0";

/// 从本次打包目录取正式组件，保持开发者自己的配置和词本隔离。
pub(super) fn desktop_bundle(root: &std::path::Path) -> std::path::PathBuf {
    root.join("release")
        .join(env!("CARGO_PKG_VERSION"))
        .join(format!("speech-{}", std::env::consts::OS))
}

/// 固定索引只有五列 ASCII 标识和路径。还原前校验编号和原文，拒绝词库漂移。
pub(super) fn speech_samples(root: &std::path::Path) -> Vec<(Kind, String)> {
    use std::collections::HashMap;
    let mut books = HashMap::<&str, serde_json::Value>::new();
    let index = std::fs::read_to_string(root.join("docs/tts/samples.csv")).unwrap();
    let mut samples = Vec::new();
    for line in index.lines().skip(1) {
        let columns: Vec<_> = line.trim_matches('"').split("\",\"").collect();
        assert_eq!(columns.len(), 5);
        let id = columns[0];
        assert_eq!(id, format!("S{:03}", samples.len() + 1));
        let (name, pointer) = columns[3].split_once('#').unwrap();
        let book = books.entry(name).or_insert_with(|| {
            let bytes = std::fs::read(root.join("dist/books").join(name)).unwrap();
            serde_json::from_slice(&bytes).unwrap()
        });
        let text = book.pointer(pointer).unwrap().as_str().unwrap();
        assert_eq!(
            format!("{:x}", Sha256::digest(text.as_bytes())),
            columns[4],
            "{id}"
        );
        let kind = match columns[1] {
            "word" => Kind::Word,
            "sentence" => Kind::Sentence,
            _ => panic!("未知样本类型 {id}"),
        };
        samples.push((kind, text.to_owned()));
    }
    assert_eq!(samples.len(), 200);
    samples
}

/// 通过真实设置、分派和缓存入口检查发布组件。进程级路径与会话需要单独运行。
#[cfg(any(target_os = "windows", target_os = "linux"))]
#[tokio::test]
#[ignore = "单独运行，需准备同版本完整词库、桌面组件和 BEIDANCI_PHON_FIXTURES"]
async fn real_offline_speech_pipeline() {
    let root = std::path::PathBuf::from(std::env::var_os("BEIDANCI_PHON_FIXTURES").unwrap());
    let samples = speech_samples(&root);
    local::pack::init(&desktop_bundle(&root), None);
    let pack = local::inspect();
    assert_eq!(pack.status, "ready");
    // 在同一数据库保留可达的在线地址，确保所有本地分支都不与服务建立连接。
    let service = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    service.set_nonblocking(true).unwrap();
    let db = configured_database(&format!("http://{}", service.local_addr().unwrap()));
    let previous = settings::revision(&connection(&db).unwrap()).unwrap();
    let saved = commit_speech(&db, local_draft(previous), &pack).unwrap();
    let revision = Some(saved.revision);
    assert_eq!(
        draft_voices(&db, local_draft(saved.revision))
            .await
            .unwrap(),
        ["eleanor"]
    );
    let miss = synthesize_audio(&db, "apple", &Kind::Word, false, true, revision, None)
        .await
        .unwrap();
    assert!(miss.is_empty());
    for kind in [Some(Kind::Word), Some(Kind::Sentence), None] {
        let wav = preview_audio(&db, local_draft(saved.revision), kind, false, read_key)
            .await
            .unwrap();
        assert_eq!(&wav[..4], b"RIFF");
    }
    for (text, kind) in [("apple", Kind::Word), (SAMPLE, Kind::Sentence)] {
        let miss = synthesize_audio(&db, text, &kind, false, true, revision, None)
            .await
            .unwrap();
        assert!(miss.is_empty(), "试听应绕过学习缓存");
    }
    assert!(
        synthesize_audio(&db, "zzzzqxwv", &Kind::Word, false, false, revision, None)
            .await
            .unwrap_err()
            .contains("zzzzqxwv")
    );
    let output = std::env::var_os("BEIDANCI_WAV_OUTPUT").map(std::path::PathBuf::from);
    if let Some(dir) = &output {
        std::fs::create_dir_all(dir).unwrap();
    }
    for (index, (kind, text)) in samples.iter().enumerate() {
        let id = format!("S{:03}", index + 1);
        let start = std::time::Instant::now();
        let audio = synthesize_audio(&db, text, kind, false, false, revision, None)
            .await
            .unwrap_or_else(|error| panic!("{id} {error}"));
        let elapsed = start.elapsed();
        assert_eq!(&audio[..4], b"RIFF");
        assert_eq!(&audio[8..12], b"WAVE");
        assert_eq!(&audio[24..28], &24000u32.to_le_bytes());
        assert_eq!(&audio[40..44], &((audio.len() - 44) as u32).to_le_bytes());
        let peak = audio[44..]
            .chunks_exact(2)
            .map(|pair| i16::from_le_bytes([pair[0], pair[1]]).unsigned_abs())
            .max()
            .unwrap();
        assert!((1..=32113).contains(&peak), "{id} 峰值 {peak}");
        let lookup = std::time::Instant::now();
        let hit = synthesize_audio(&db, text, kind, false, true, revision, None)
            .await
            .unwrap();
        let cache_time = lookup.elapsed();
        assert!(hit == audio, "{id} 缓存内容不一致");
        println!(
            "{id},{:.3},{:.3},{},{peak}",
            elapsed.as_secs_f64() * 1000.,
            cache_time.as_secs_f64() * 1000.,
            audio.len()
        );
        if let Some(dir) = &output {
            std::fs::write(dir.join(format!("{id}.wav")), audio).unwrap();
        }
    }
    let connection = connection(&db).unwrap();
    let count: i64 = connection
        .query_row(
            "SELECT count(*) FROM sqlite_master WHERE name='speech_cache'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(count, 0, "本地合成不应创建在线缓存");
    assert_eq!(settings::revision(&connection).unwrap(), saved.revision);
    assert_eq!(
        service.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    drop(connection);
    local::shutdown().await;
}

/// 构造独立于磁盘和模型的语音包状态。
fn fixture_pack(status: &'static str) -> local::Pack {
    let ready = status == "ready";
    local::Pack {
        status,
        version: ready.then_some("test-v1"),
        bytes: ready.then_some(32_000_000),
        voices: if ready { vec!["eleanor"] } else { Vec::new() },
    }
}

/// 生成以合法 MP3 标头开头、指定长度的测试音频。
fn mp3_with_len(length: usize) -> Vec<u8> {
    assert!(length >= FAKE_MP3.len());
    let mut audio = vec![0u8; length];
    audio[..FAKE_MP3.len()].copy_from_slice(FAKE_MP3);
    audio
}

/// 创建已保存本地模拟服务地址的内存数据库，测试不访问凭据管理器。
fn configured_database(base_url: &str) -> Database {
    let mut connection = Connection::open_in_memory().unwrap();
    let draft: Draft = serde_json::from_value(serde_json::json!({
        "engine": "online", "baseUrl": base_url, "voice": "en-US-AvaNeural",
        "wordSpeed": 0.9, "sentenceSpeed": 1.0, "autoWord": false, "autoSentence": false,
        "key": null, "clearKey": false
    }))
    .unwrap();
    settings::save(&mut connection, draft, &fixture_pack("missing")).unwrap();
    Database(std::sync::Mutex::new(connection))
}

/// 构造旧客户端的表单，测试可显式加入新字段。
fn legacy_draft(base_url: &str) -> serde_json::Value {
    serde_json::json!({
        "baseUrl": base_url, "voice": "en-US-AvaNeural",
        "wordSpeed": 0.9, "sentenceSpeed": 1.0, "autoWord": false, "autoSentence": false,
        "key": null, "clearKey": false
    })
}

/// 设置页使用的本地表单必须携带已读取的配置版本。
fn local_draft(revision: u64) -> Draft {
    let mut draft = legacy_draft("");
    draft["engine"] = "local".into();
    draft["expectedRevision"] = revision.into();
    serde_json::from_value(draft).unwrap()
}

/// 测试各用独立数据库，不发布版本到应用进程共用的原生会话。
fn save_fixture(db: &Database, draft: Draft) -> settings::Saved {
    let mut connection = connection(db).unwrap();
    settings::save(&mut connection, draft, &fixture_pack("ready"))
        .unwrap()
        .0
}

/// 新库可重复读取默认值，写入默认表单仍保留版本和唯一设置记录。
#[test]
fn initializes_local_preferences_without_selecting_a_pack() {
    for status in ["ready", "missing"] {
        let mut connection = Connection::open_in_memory().unwrap();
        let pack = fixture_pack(status);
        for _ in 0..2 {
            let saved = settings::load(&connection).unwrap();
            let view = serde_json::to_value(saved.view(pack.clone())).unwrap();
            assert_eq!(view["engine"], "online");
            assert_eq!(view["baseUrl"], "");
            assert_eq!(view["voice"], "en-US-AvaNeural");
            assert_eq!(view["wordSpeed"], 0.9);
            assert_eq!(view["sentenceSpeed"], 1.0);
            assert_eq!(view["autoWord"], false);
            assert_eq!(view["autoSentence"], false);
            assert_eq!(view["localVoice"], "eleanor");
            assert_eq!(view["localPreload"], true);
            assert_eq!(view["localPack"]["status"], status);
            assert_eq!(view["revision"], 0);
        }
        let draft = serde_json::from_value(legacy_draft("")).unwrap();
        let (saved, changed) = settings::save(&mut connection, draft, &pack).unwrap();
        assert!(!changed);
        assert_eq!(saved.revision, 0);
        let entries: u32 = connection
            .query_row("SELECT count(*) FROM speech_local_settings", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(entries, 1);
    }
}

/// 旧草稿保留离线和凭据引用，离线隐藏字段和失效版本不能改写在线配置。
#[test]
fn preserves_online_credential_reference_when_saving_local_settings() {
    let db = configured_database("http://example.test");
    let pack = fixture_pack("ready");
    let missing = fixture_pack("missing");
    let mut connection = connection(&db).unwrap();
    connection
        .execute(
            "UPDATE speech_settings SET credential_slot = 'original'",
            [],
        )
        .unwrap();
    let revision = settings::revision(&connection).unwrap();
    assert!(settings::save(&mut connection, local_draft(revision), &missing).is_err());
    let (saved, changed) = settings::save_with_credentials(
        &mut connection,
        local_draft(revision),
        &pack,
        |_, _| panic!("离线保存不应写入凭据"),
        |_| panic!("离线保存不应删除凭据"),
    )
    .unwrap();
    assert!(changed);
    assert_eq!(saved.revision, revision + 1);
    assert_eq!(saved.local.engine, Engine::Local);
    assert_eq!(saved.credential_slot.as_deref(), Some("original"));
    assert_eq!(
        saved.preferences.base_url,
        "http://example.test/v1/audio/speech"
    );

    let mut old_form = legacy_draft("无效隐藏地址");
    old_form["voice"] = "无效隐藏音色".into();
    old_form["wordSpeed"] = 0.5.into();
    for (field, value) in [("key", "replacement".into()), ("clearKey", true.into())] {
        let mut contaminated = old_form.clone();
        contaminated[field] = value;
        let draft = serde_json::from_value(contaminated).unwrap();
        assert!(settings::save(&mut connection, draft, &missing).is_err());
        assert_eq!(settings::revision(&connection).unwrap(), saved.revision);
    }
    let draft = serde_json::from_value(old_form.clone()).unwrap();
    let (updated, changed) = settings::save(&mut connection, draft, &missing).unwrap();
    assert!(changed);
    assert_eq!(updated.local.engine, Engine::Local);
    assert_eq!(updated.preferences.base_url, saved.preferences.base_url);
    assert_eq!(updated.preferences.voice, saved.preferences.voice);
    assert_eq!(updated.preferences.word_speed, 0.5);
    assert_eq!(updated.credential_slot, saved.credential_slot);

    let draft = serde_json::from_value(old_form).unwrap();
    let (repeated, changed) = settings::save(&mut connection, draft, &missing).unwrap();
    assert!(!changed);
    assert_eq!(repeated.revision, updated.revision);
    let mut online = legacy_draft("http://example.test/v1/");
    online["engine"] = "online".into();
    online["expectedRevision"] = revision.into();
    let draft = serde_json::from_value(online.clone()).unwrap();
    assert_eq!(
        settings::save(&mut connection, draft, &missing)
            .err()
            .as_deref(),
        Some(settings::STALE_REVISION)
    );
    online["expectedRevision"] = updated.revision.into();
    let draft = serde_json::from_value(online).unwrap();
    let (online, _) = settings::save(&mut connection, draft, &missing).unwrap();
    assert_eq!(online.local.engine, Engine::Online);
    assert_eq!(online.credential_slot.as_deref(), Some("original"));
}

/// 省略的新增字段兼容旧客户端，显式空值、未知枚举和非法语速均无效。
#[test]
fn validates_engine_voice_kind_and_speed_at_the_boundary() {
    let form = legacy_draft("");
    assert!(serde_json::from_value::<Draft>(form.clone()).is_ok());
    for field in ["engine", "localVoice", "localPreload", "expectedRevision"] {
        let mut invalid = form.clone();
        invalid[field] = serde_json::Value::Null;
        assert!(serde_json::from_value::<Draft>(invalid).is_err(), "{field}");
    }
    let mut invalid = form.clone();
    invalid["engine"] = "unknown".into();
    assert!(serde_json::from_value::<Draft>(invalid).is_err());
    assert!(serde_json::from_value::<Kind>("unknown".into()).is_err());
    let mut invalid = form.clone();
    invalid["localVoice"] = "ghost".into();
    let mut connection = Connection::open_in_memory().unwrap();
    let pack = fixture_pack("ready");
    assert!(settings::save(
        &mut connection,
        serde_json::from_value(invalid).unwrap(),
        &pack
    )
    .is_err());
    for speed in [0.49, 2.01, f64::NAN] {
        let mut draft: Draft = serde_json::from_value(form.clone()).unwrap();
        draft.preferences.sentence_speed = speed;
        assert!(settings::save(&mut connection, draft, &pack).is_err());
    }
    assert_eq!(settings::revision(&connection).unwrap(), 0);
    let mut form = form;
    form["wordSpeed"] = 0.5.into();
    form["sentenceSpeed"] = 2.0.into();
    let (saved, _) = settings::save(
        &mut connection,
        serde_json::from_value(form).unwrap(),
        &pack,
    )
    .unwrap();
    assert_eq!(saved.preferences.word_speed, 0.5);
    assert_eq!(saved.preferences.sentence_speed, 2.0);
}

/// SQLite 在提交阶段失败时同时回滚两个设置表和版本，并移除新写的凭据。
#[test]
fn rolls_back_settings_revision_and_credentials_on_commit_failure() {
    let db = configured_database("http://example.test");
    let mut connection = connection(&db).unwrap();
    connection
        .execute_batch(
            "PRAGMA foreign_keys = ON;
             UPDATE speech_settings SET credential_slot = 'original';
             CREATE TABLE test_parent (id INTEGER PRIMARY KEY);
             CREATE TABLE test_child (id INTEGER REFERENCES test_parent(id) DEFERRABLE INITIALLY DEFERRED);
             CREATE TRIGGER test_fail_commit AFTER INSERT ON speech_local_settings
                 BEGIN INSERT INTO test_child VALUES (1); END;",
        )
        .unwrap();
    let revision = settings::revision(&connection).unwrap();
    let mut draft = legacy_draft("http://example.test");
    draft["key"] = "test-credential".into();
    draft["wordSpeed"] = 1.4.into();
    draft["localPreload"] = false.into();
    draft["expectedRevision"] = revision.into();
    let entries = std::cell::RefCell::new(Vec::new());
    let result = settings::save_with_credentials(
        &mut connection,
        serde_json::from_value(draft.clone()).unwrap(),
        &fixture_pack("ready"),
        |account, _| {
            entries.borrow_mut().push(account.to_owned());
            Ok(())
        },
        |account| {
            assert_eq!(entries.borrow_mut().pop().as_deref(), Some(account));
            Ok(())
        },
    );
    assert_eq!(result.err().as_deref(), Some(DATABASE_ERROR));
    assert!(entries.into_inner().is_empty());
    let saved = settings::load(&connection).unwrap();
    assert_eq!(saved.revision, revision);
    assert_eq!(saved.preferences.word_speed, 0.9);
    assert_eq!(saved.credential_slot.as_deref(), Some("original"));
    assert_eq!(
        serde_json::to_value(saved.view(fixture_pack("ready"))).unwrap()["localPreload"],
        true
    );

    connection
        .execute_batch("DROP TRIGGER test_fail_commit")
        .unwrap();
    let pack = fixture_pack("ready");
    let result = settings::save_with_credentials(
        &mut connection,
        serde_json::from_value(draft.clone()).unwrap(),
        &pack,
        |_, _| Err("无法保存语音密钥。".into()),
        |_| panic!("新凭据写入失败时不应删除旧凭据"),
    );
    assert!(result.is_err());
    assert_eq!(settings::revision(&connection).unwrap(), revision);
    let (saved, changed) = settings::save_with_credentials(
        &mut connection,
        serde_json::from_value(draft).unwrap(),
        &pack,
        |_, _| Ok(()),
        |_| Err("无法移除旧凭据。".into()),
    )
    .unwrap();
    assert!(changed);
    assert_eq!(saved.revision, revision + 1);
    assert_ne!(saved.credential_slot.as_deref(), Some("original"));
}

/// 兼容短地址和完整地址，保留反向代理的路径前缀，并拒绝携带凭据的 URL。
#[test]
fn accepts_supported_service_addresses() {
    for address in [
        "http://EXAMPLE.test/",
        "http://example.test/v1/",
        "http://example.test/v1/audio/speech",
    ] {
        assert_eq!(
            normalize_endpoint(address).unwrap().unwrap().as_str(),
            "http://example.test/v1/audio/speech"
        );
    }
    assert_eq!(
        normalize_endpoint("https://example.test/edge/v1")
            .unwrap()
            .unwrap()
            .as_str(),
        "https://example.test/edge/v1/audio/speech"
    );
    assert!(normalize_endpoint(" ").unwrap().is_none());
    for invalid in [
        "file:///test",
        "http://example.test?v=1",
        "http://example.test#test",
        "http://fake@example.test",
    ] {
        assert!(normalize_endpoint(invalid).is_err());
    }
}

/// 单词和例句分别使用自己的速度和自动开关，手动播放不依赖自动播放。
#[test]
fn respects_per_kind_playback_switches() {
    let mut preferences = settings::Preferences::default();
    assert!(preferences.base_url.is_empty());
    assert_eq!(preferences.voice, "en-US-AvaNeural");
    assert_eq!(Kind::Word.speed(&preferences, false), Some(0.9));
    assert_eq!(Kind::Word.speed(&preferences, true), None);
    preferences.auto_word = true;
    assert_eq!(Kind::Word.speed(&preferences, true), Some(0.9));
    assert_eq!(Kind::Sentence.speed(&preferences, true), None);
    assert_eq!(Kind::Sentence.speed(&preferences, false), Some(1.0));
}

/// 旧版关闭总开关的数据仍可直接发音，再次保存时继续满足旧表的非空列约束。
#[test]
fn ignores_legacy_disabled_flag_and_saves_enabled_for_old_schema() {
    let mut connection = Connection::open_in_memory().unwrap();
    settings::load(&connection).unwrap();
    connection
        .execute(
            "INSERT INTO speech_settings (id, enabled, base_url, voice, word_speed,
                sentence_speed, auto_word, auto_sentence, credential_slot)
                VALUES (1, 0, 'http://example.test/v1/audio/speech', 'en-US-AvaNeural', 0.9, 1.0, 0, 0, NULL)",
            [],
        )
        .unwrap();
    let saved = settings::load(&connection).unwrap();
    assert_eq!(Kind::Word.speed(&saved.preferences, false), Some(0.9));
    assert_eq!(Kind::Sentence.speed(&saved.preferences, true), None);
    let draft: Draft = serde_json::from_value(serde_json::json!({
        "baseUrl": "http://example.test/v1/audio/speech", "voice": "en-US-AvaNeural",
        "wordSpeed": 0.9, "sentenceSpeed": 1.0, "autoWord": false, "autoSentence": false,
        "key": null, "clearKey": false
    }))
    .unwrap();
    settings::save(&mut connection, draft, &fixture_pack("missing")).unwrap();
    let enabled: bool = connection
        .query_row(
            "SELECT enabled FROM speech_settings WHERE id = 1",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert!(enabled);
    let view = serde_json::to_value(
        settings::load(&connection)
            .unwrap()
            .view(fixture_pack("missing")),
    )
    .unwrap();
    assert!(view.get("enabled").is_none());
}

/// 同一规范化端点可继续使用凭据，更换协议、主机和路径时必须切断关联。
#[test]
fn binds_credentials_to_exact_normalized_endpoint() {
    let mut connection = Connection::open_in_memory().unwrap();
    let mut draft: Draft = serde_json::from_value(serde_json::json!({
        "baseUrl": "http://example.test:5050/v1", "voice": "en-GB-SoniaNeural",
        "wordSpeed": 0.9, "sentenceSpeed": 1.0, "autoWord": true, "autoSentence": false,
        "key": null, "clearKey": false
    }))
    .unwrap();
    settings::save(&mut connection, draft, &fixture_pack("missing")).unwrap();
    connection
        .execute(
            "UPDATE speech_settings SET credential_slot = 'fake-slot'",
            [],
        )
        .unwrap();
    let saved = settings::load(&connection).unwrap();
    let equivalent = normalize_endpoint("http://EXAMPLE.test:5050/")
        .unwrap()
        .unwrap();
    assert_eq!(saved.slot_for(&equivalent, false), Some("fake-slot"));
    assert!(saved.slot_for(&equivalent, true).is_none());
    for different in [
        "https://example.test:5050",
        "http://another.test:5050",
        "http://example.test:5051",
        "http://example.test:5050/edge",
    ] {
        let url = normalize_endpoint(different).unwrap().unwrap();
        assert!(saved.slot_for(&url, false).is_none());
    }
    let view = serde_json::to_value(saved.view(fixture_pack("missing"))).unwrap();
    assert_eq!(view["hasKey"], true);
    assert!(view.get("enabled").is_none());
    assert_eq!(view["voice"], "en-GB-SoniaNeural");
    assert_eq!(view["wordSpeed"], 0.9);
    assert!(view.get("key").is_none());
    assert!(!view.to_string().contains("fake-slot"));

    // 使用没有关联槽位的表单校验假密钥，测试不访问凭据管理器。
    draft = serde_json::from_value(serde_json::json!({
        "baseUrl": "http://example.test", "voice": "en-US-AvaNeural",
        "wordSpeed": 0.9, "sentenceSpeed": 1.0, "autoWord": true, "autoSentence": false,
        "key": "FAKE\nSECRET", "clearKey": false
    }))
    .unwrap();
    let error = draft.validate().unwrap_err();
    assert!(!error.contains("SECRET"));
    assert_eq!(
        settings::load(&connection)
            .unwrap()
            .slot_for(&equivalent, false),
        Some("fake-slot")
    );
}

/// 缓存按服务和语音参数区分，且淘汰旧的 MP3。
#[test]
fn keeps_recent_mp3_without_crossing_settings() {
    let connection = Connection::open_in_memory().unwrap();
    let endpoint = normalize_endpoint("http://example.test").unwrap().unwrap();
    let key = cache_key(&endpoint, None, "en-US-AvaNeural", 0.9, "test");
    assert!(read_cache(&connection, &key).is_none());
    write_cache(&connection, &key, FAKE_MP3);
    assert_eq!(read_cache(&connection, &key).as_deref(), Some(FAKE_MP3));
    for other in [
        cache_key(&endpoint, None, "en-US-AvaNeural", 1.0, "test"),
        cache_key(&endpoint, None, "en-GB-SoniaNeural", 0.9, "test"),
        cache_key(&endpoint, Some("fake-slot"), "en-US-AvaNeural", 0.9, "test"),
        cache_key(&endpoint, None, "en-US-AvaNeural", 0.9, "testing"),
    ] {
        assert!(read_cache(&connection, &other).is_none());
    }
    for index in 0..CACHE_ENTRIES {
        write_cache(&connection, &index.to_string(), FAKE_MP3);
    }
    assert!(read_cache(&connection, &key).is_none());
    assert_eq!(
        read_cache(&connection, &(CACHE_ENTRIES - 1).to_string()).as_deref(),
        Some(FAKE_MP3)
    );
    let count: i64 = connection
        .query_row("SELECT COUNT(*) FROM speech_cache", [], |row| row.get(0))
        .unwrap();
    assert_eq!(count, i64::from(CACHE_ENTRIES));
}

/// 缓存键格式保持稳定，升级保留策略后仍能复用历史缓存。
#[test]
fn preserves_existing_cache_identity() {
    let endpoint = normalize_endpoint("http://example.test").unwrap().unwrap();
    assert_eq!(
        cache_key(&endpoint, None, "en-US-AvaNeural", 0.9, "test"),
        "c686ee07f12c056694e7082a6a93b2057a18ad09b6d64e907b403f2b0a89a78b"
    );
}

/// 重写已有缓存键会刷新为最新写入，条目上限只淘汰更旧的记录。
#[test]
fn refreshing_existing_cache_key_marks_it_as_newest() {
    let connection = Connection::open_in_memory().unwrap();
    write_cache(&connection, "kept", FAKE_MP3);
    write_cache(&connection, "older", FAKE_MP3);
    write_cache(&connection, "kept", FAKE_MP3);
    for index in 0..(CACHE_ENTRIES - 1) {
        write_cache(&connection, &format!("new-{index}"), FAKE_MP3);
    }
    assert!(read_cache(&connection, "older").is_none());
    assert_eq!(read_cache(&connection, "kept").as_deref(), Some(FAKE_MP3));
}

/// MP3 总字节超过 2 MiB 时按最近写入顺序淘汰，并保留恰好达到上限的记录。
#[test]
fn caps_cache_bytes_while_keeping_newest_writes() {
    let connection = Connection::open_in_memory().unwrap();
    let chunk = 800 * 1024;
    let first = mp3_with_len(chunk);
    let second = mp3_with_len(chunk);
    let third = mp3_with_len(chunk);
    write_cache(&connection, "first", &first);
    write_cache(&connection, "second", &second);
    write_cache(&connection, "third", &third);
    assert!(read_cache(&connection, "first").is_none());
    assert!(read_cache(&connection, "second").is_some());
    assert!(read_cache(&connection, "third").is_some());

    let fourth = mp3_with_len(CACHE_BYTES as usize - chunk);
    write_cache(&connection, "fourth", &fourth);
    assert!(read_cache(&connection, "second").is_none());
    assert!(read_cache(&connection, "third").is_some());
    assert!(read_cache(&connection, "fourth").is_some());
    let total: i64 = connection
        .query_row(
            "SELECT COALESCE(SUM(length(mp3)), 0) FROM speech_cache",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(total, CACHE_BYTES);

    let oversized = mp3_with_len(CACHE_BYTES as usize + 1);
    write_cache(&connection, "oversized", &oversized);
    assert!(read_cache(&connection, "oversized").is_none());
    assert!(read_cache(&connection, "fourth").is_some());
    let total: i64 = connection
        .query_row("SELECT SUM(length(mp3)) FROM speech_cache", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(total, CACHE_BYTES);
}

/// 写入或淘汰失败时整个事务回滚，不留下部分写入或误删旧缓存。
#[test]
fn rolls_back_cache_write_when_retention_fails() {
    let connection = Connection::open_in_memory().unwrap();
    let existing = mp3_with_len(CACHE_BYTES as usize);
    write_cache(&connection, "existing", &existing);
    connection
        .execute_batch(
            "CREATE TRIGGER block_cache_delete BEFORE DELETE ON speech_cache
             BEGIN SELECT RAISE(ABORT, 'blocked'); END;",
        )
        .unwrap();
    write_cache(&connection, "new", FAKE_MP3);
    assert!(read_cache(&connection, "new").is_none());
    assert!(read_cache(&connection, "existing").is_some());
    let count: i64 = connection
        .query_row("SELECT COUNT(*) FROM speech_cache", [], |row| row.get(0))
        .unwrap();
    assert_eq!(count, 1);
}

/// 升级时已有的缓存即使没有新写入，也只保留预算范围内最近的音频。
#[test]
fn trims_legacy_cache_on_startup() {
    let connection = Connection::open_in_memory().unwrap();
    connection.execute_batch(CACHE_SCHEMA).unwrap();
    for key in ["old", "new"] {
        connection
            .execute(
                "INSERT INTO speech_cache (cache_key, mp3) VALUES (?1, ?2)",
                params![key, mp3_with_len(1100 * 1024)],
            )
            .unwrap();
    }
    trim_cache(&connection).unwrap();
    assert!(read_cache(&connection, "old").is_none());
    assert!(read_cache(&connection, "new").is_some());
}

/// 仅查缓存时，未命中返回空音频，已命中时直接返回。监听队列应始终为空。
#[tokio::test]
async fn cache_only_skips_network_and_preserves_automatic_skip() {
    let service = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    service.set_nonblocking(true).unwrap();
    let database = configured_database(&format!("http://{}", service.local_addr().unwrap()));
    assert!(
        synthesize_audio(&database, "", &Kind::Word, true, false, None, None)
            .await
            .unwrap()
            .is_empty()
    );
    assert!(
        synthesize_audio(&database, "apple", &Kind::Word, false, true, None, None)
            .await
            .unwrap()
            .is_empty()
    );
    {
        let connection = database.0.lock().unwrap();
        let table_count: u32 = connection
            .query_row(
                "SELECT count(*) FROM sqlite_schema WHERE name = 'speech_cache'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(table_count, 0);
        let key = current_cache_key(&connection, &Kind::Word, false, "apple").unwrap();
        write_cache(&connection, &key, FAKE_MP3);
    }
    assert_eq!(
        synthesize_audio(&database, "apple", &Kind::Word, false, true, None, None)
            .await
            .unwrap(),
        FAKE_MP3
    );
    assert_eq!(
        service.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}

/// 保存本地模式后，旧客户端和恶意在线草稿都不能触达保留的在线服务。
#[tokio::test]
async fn routes_local_cache_and_rejects_online_drafts_while_local_is_saved() {
    let service = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    service.set_nonblocking(true).unwrap();
    let base_url = format!("http://{}", service.local_addr().unwrap());
    let db = configured_database(&base_url);
    let revision = {
        let connection = connection(&db).unwrap();
        connection
            .execute(
                "UPDATE speech_settings SET credential_slot = 'not-installed'",
                [],
            )
            .unwrap();
        let key = current_cache_key(&connection, &Kind::Word, false, "apple").unwrap();
        write_cache(&connection, &key, FAKE_MP3);
        settings::revision(&connection).unwrap()
    };
    let saved = save_fixture(&db, local_draft(revision));
    assert!(
        synthesize_audio(&db, "apple", &Kind::Word, false, true, None, None)
            .await
            .unwrap()
            .is_empty()
    );
    let mut online_draft = legacy_draft(&base_url);
    online_draft["engine"] = "online".into();
    online_draft["key"] = "test-credential".into();
    assert_eq!(
        preview_audio(
            &db,
            serde_json::from_value(online_draft.clone()).unwrap(),
            None,
            false,
            read_key
        )
        .await
        .unwrap_err(),
        "请先保存高级在线模式，再使用在线语音服务。"
    );
    assert_eq!(
        draft_voices(&db, serde_json::from_value(online_draft).unwrap())
            .await
            .unwrap_err(),
        "请先保存高级在线模式，再使用在线语音服务。"
    );
    assert_eq!(
        synthesize_audio(
            &db,
            "apple",
            &Kind::Word,
            false,
            false,
            Some(revision),
            None
        )
        .await
        .unwrap_err(),
        settings::STALE_REVISION
    );
    let mut online = legacy_draft(&base_url);
    online["engine"] = "online".into();
    online["expectedRevision"] = saved.revision.into();
    let online = serde_json::from_value(online).unwrap();
    save_fixture(&db, online);
    assert_eq!(
        synthesize_audio(
            &db,
            "apple",
            &Kind::Word,
            false,
            false,
            Some(saved.revision),
            None
        )
        .await
        .unwrap_err(),
        settings::STALE_REVISION
    );
    assert_eq!(
        synthesize_audio(&db, "apple", &Kind::Word, false, true, None, None)
            .await
            .unwrap(),
        FAKE_MP3
    );
    assert_eq!(
        service.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}

/// 无法识别的本地配置和数据库读取错误均拒绝分派。
#[tokio::test]
async fn rejects_requests_when_saved_settings_cannot_be_read() {
    let service = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    service.set_nonblocking(true).unwrap();
    let base_url = format!("http://{}", service.local_addr().unwrap());
    let db = configured_database(&base_url);
    connection(&db)
        .unwrap()
        .execute_batch(
            "PRAGMA ignore_check_constraints = ON;
             UPDATE speech_local_settings SET engine = 'unknown';",
        )
        .unwrap();
    let error = synthesize_audio(&db, "apple", &Kind::Word, false, false, None, None)
        .await
        .unwrap_err();
    assert!(error.contains("本机语音设置无效"));
    connection(&db)
        .unwrap()
        .execute_batch(
            "DROP TABLE speech_local_settings;
             CREATE TABLE speech_local_settings (id INTEGER PRIMARY KEY);",
        )
        .unwrap();
    let draft = serde_json::from_value(legacy_draft(&base_url)).unwrap();
    assert_eq!(draft_voices(&db, draft).await.unwrap_err(), DATABASE_ERROR);
    assert_eq!(
        service.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}

/// 持有已过期快照的任务即使被轮询也不会启动 HTTP 传输。
#[tokio::test]
async fn rejects_pending_transport_before_its_first_poll() {
    let db = configured_database("http://example.test");
    let revision = settings::revision(&connection(&db).unwrap()).unwrap();
    save_fixture(&db, local_draft(revision));
    let error = start_online::<()>(&db, revision, async {
        panic!("过期请求不可开始传输");
    })
    .await
    .unwrap_err();
    assert_eq!(error, settings::STALE_REVISION);
}

/// 读完回环请求再发送响应，避免连接关闭时丢失尚未接收的正文。
fn accept_request(service: &std::net::TcpListener) -> std::net::TcpStream {
    accept_request_parts(service).0
}

/// 同时保留回环请求头和正文，供测试核对实际发送的目标和参数。
fn accept_request_parts(
    service: &std::net::TcpListener,
) -> (std::net::TcpStream, Vec<String>, Vec<u8>) {
    use std::io::{BufRead, BufReader, Read};
    let (mut stream, _) = service.accept().unwrap();
    stream
        .set_read_timeout(Some(std::time::Duration::from_secs(4)))
        .unwrap();
    let mut reader = BufReader::new(&mut stream);
    let mut length = 0;
    let mut headers = Vec::new();
    for line in reader.by_ref().lines() {
        let line = line.unwrap();
        if line.is_empty() {
            break;
        }
        if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length: ") {
            length = value.parse().unwrap();
        }
        headers.push(line);
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).unwrap();
    (stream, headers, body)
}

/// 本地模式下，旧请求、其他操作和更改过的在线配置均不能联络服务。
#[tokio::test]
async fn rejects_online_actions_without_an_explicit_unchanged_saved_profile() {
    let service = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    service.set_nonblocking(true).unwrap();
    let base_url = format!("http://{}", service.local_addr().unwrap());
    let db = configured_database(&base_url);
    let revision = settings::revision(&connection(&db).unwrap()).unwrap();
    let saved = save_fixture(&db, local_draft(revision));
    let mut online = legacy_draft(&saved.preferences.base_url);
    online["engine"] = "online".into();
    online["expectedRevision"] = saved.revision.into();
    let denied = "请先保存高级在线模式，再使用在线语音服务。";
    let no_credential = |_: &Url, _: Option<&str>| panic!("被拒绝的请求不可读取凭据");

    for (kind, explicit) in [
        (None, true),
        (Some(Kind::Word), true),
        (Some(Kind::Sentence), false),
    ] {
        let draft = serde_json::from_value(online.clone()).unwrap();
        assert_eq!(
            preview_audio(&db, draft, kind, explicit, no_credential)
                .await
                .unwrap_err(),
            denied
        );
    }
    for (field, value) in [
        (
            "baseUrl",
            serde_json::Value::String(format!("{base_url}/edited")),
        ),
        ("voice", "en-GB-SoniaNeural".into()),
        ("key", "replacement".into()),
        ("clearKey", true.into()),
    ] {
        let mut edited = online.clone();
        edited[field] = value;
        let draft = serde_json::from_value(edited).unwrap();
        assert_eq!(
            preview_audio(&db, draft, Some(Kind::Sentence), true, no_credential)
                .await
                .unwrap_err(),
            denied
        );
    }
    let mut unversioned = online.clone();
    unversioned
        .as_object_mut()
        .unwrap()
        .remove("expectedRevision");
    assert_eq!(
        preview_audio(
            &db,
            serde_json::from_value(unversioned).unwrap(),
            Some(Kind::Sentence),
            true,
            no_credential,
        )
        .await
        .unwrap_err(),
        denied
    );
    assert_eq!(
        draft_voices(&db, serde_json::from_value(online.clone()).unwrap())
            .await
            .unwrap_err(),
        denied
    );
    online["expectedRevision"] = revision.into();
    assert_eq!(
        preview_audio(
            &db,
            serde_json::from_value(online).unwrap(),
            Some(Kind::Sentence),
            true,
            no_credential,
        )
        .await
        .unwrap_err(),
        settings::STALE_REVISION
    );
    assert!(synthesize_audio(
        &db,
        SAMPLE,
        &Kind::Sentence,
        true,
        false,
        Some(saved.revision),
        None
    )
    .await
    .unwrap()
    .is_empty());

    let unconfigured = Database(std::sync::Mutex::new(Connection::open_in_memory().unwrap()));
    let saved = save_fixture(&unconfigured, local_draft(0));
    let mut draft = legacy_draft("");
    draft["engine"] = "online".into();
    draft["expectedRevision"] = saved.revision.into();
    assert_eq!(
        preview_audio(
            &unconfigured,
            serde_json::from_value(draft).unwrap(),
            Some(Kind::Sentence),
            true,
            no_credential,
        )
        .await
        .unwrap_err(),
        MISSING_ENDPOINT
    );
    assert_eq!(
        service.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}

/// 测试连接和试听共用固定例句，只读取保留的凭据，并拒绝保存后的迟到响应。
#[tokio::test]
async fn explicitly_tests_and_previews_saved_online_profile_without_writes() {
    use std::{io::Write, sync::mpsc, time::Duration};

    let service = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let base_url = format!("http://{}/proxy", service.local_addr().unwrap());
    let db = configured_database(&base_url);
    let revision = {
        let connection = connection(&db).unwrap();
        connection
            .execute(
                "UPDATE speech_settings SET voice = 'en-GB-SoniaNeural',
                    credential_slot = 'preserved-slot', auto_sentence = 1",
                [],
            )
            .unwrap();
        settings::revision(&connection).unwrap()
    };
    let mut local = legacy_draft("");
    local["engine"] = "local".into();
    local["expectedRevision"] = revision.into();
    local["autoSentence"] = true.into();
    let saved = save_fixture(&db, serde_json::from_value(local).unwrap());
    let changes = connection(&db).unwrap().total_changes();
    let mut online = legacy_draft(&saved.preferences.base_url);
    online["engine"] = "online".into();
    online["voice"] = "en-GB-SoniaNeural".into();
    online["sentenceSpeed"] = 1.25.into();
    online["expectedRevision"] = saved.revision.into();
    let credential = "preserved-test-credential";
    let read_credential = |endpoint: &Url, slot: Option<&str>| {
        assert_eq!(endpoint.as_str(), format!("{base_url}/v1/audio/speech"));
        assert_eq!(slot, Some("preserved-slot"));
        Ok(Some(credential.into()))
    };
    let request = || {
        preview_audio(
            &db,
            serde_json::from_value(online.clone()).unwrap(),
            Some(Kind::Sentence),
            true,
            read_credential,
        )
    };
    let (seen, arrived) = tokio::sync::oneshot::channel();
    let (release, released) = mpsc::channel();
    let authorization = format!("Bearer {credential}");
    let server = std::thread::spawn(move || {
        for seen in [None, None, Some(seen)] {
            let (mut stream, headers, body) = accept_request_parts(&service);
            assert_eq!(headers[0], "POST /proxy/v1/audio/speech HTTP/1.1");
            assert!(headers.iter().any(|header| {
                header.split_once(':').is_some_and(|(name, value)| {
                    name.eq_ignore_ascii_case("authorization") && value.trim() == authorization
                })
            }));
            let body: serde_json::Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(body["voice"], "en-GB-SoniaNeural");
            assert_eq!(body["input"], "Practice makes progress.");
            assert_eq!(body["speed"], 1.25);
            if let Some(seen) = seen {
                seen.send(()).unwrap();
                released.recv_timeout(Duration::from_secs(5)).unwrap();
            }
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                FAKE_MP3.len()
            )
            .unwrap();
            stream.write_all(FAKE_MP3).unwrap();
        }
    });

    assert_eq!(request().await.unwrap(), FAKE_MP3);
    assert_eq!(request().await.unwrap(), FAKE_MP3);
    assert!(synthesize_audio(
        &db,
        SAMPLE,
        &Kind::Sentence,
        true,
        true,
        Some(saved.revision),
        None
    )
    .await
    .unwrap()
    .is_empty());
    {
        let connection = connection(&db).unwrap();
        let after = settings::load(&connection).unwrap();
        assert_eq!(after.local.engine, Engine::Local);
        assert_eq!(after.revision, saved.revision);
        assert_eq!(after.credential_slot, saved.credential_slot);
        assert!(after.preferences == saved.preferences);
        assert_eq!(connection.total_changes(), changes);
        let cache_tables: u32 = connection
            .query_row(
                "SELECT count(*) FROM sqlite_schema WHERE name = 'speech_cache'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(cache_tables, 0);
    }

    let pending = request();
    tokio::pin!(pending);
    tokio::select! {
        result = arrived => result.unwrap(),
        result = &mut pending => panic!("试听请求未到达模拟服务: {result:?}"),
    }
    assert_ne!(
        save_fixture(&db, local_draft(saved.revision)).revision,
        saved.revision
    );
    release.send(()).unwrap();
    assert_eq!(pending.await.unwrap_err(), settings::STALE_REVISION);
    server.join().unwrap();
}

/// IPC-04 在真实分派入口用缓存键验证去空白及 Unicode 字符计数。
#[tokio::test]
async fn text_limits_use_trimmed_characters_before_dispatch() {
    let db = configured_database("http://127.0.0.1:1");
    for text in ["a".to_owned(), "é".repeat(2000)] {
        {
            let conn = connection(&db).unwrap();
            let key = current_cache_key(&conn, &Kind::Word, false, &text).unwrap();
            write_cache(&conn, &key, FAKE_MP3);
        }
        let request = format!(" \t{text}\n");
        let hit = synthesize_audio(&db, &request, &Kind::Word, false, true, None, None).await;
        assert_eq!(hit.unwrap(), FAKE_MP3);
    }
    for text in [String::new(), " \t".to_owned(), "é".repeat(2001)] {
        let result = synthesize_audio(&db, &text, &Kind::Word, false, true, None, None).await;
        assert!(result.unwrap_err().contains("2000"));
    }
}

/// IPC-10 / NET-02 已保存在线模式兼容旧试听调用，音色查询保留代理前缀。
#[tokio::test]
async fn explicit_online_save_enables_preview_and_voice_list() {
    use std::io::{BufRead, BufReader, Write};
    let service = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}/proxy", service.local_addr().unwrap());
    let db = configured_database(&base);
    let revision = settings::revision(&connection(&db).unwrap()).unwrap();
    let saved = save_fixture(&db, local_draft(revision));
    let online = |revision: u64| {
        let mut draft = legacy_draft(&base);
        draft["engine"] = "online".into();
        draft["expectedRevision"] = revision.into();
        serde_json::from_value(draft).unwrap()
    };
    service.set_nonblocking(true).unwrap();
    assert!(
        preview_audio(&db, online(saved.revision), None, false, read_key)
            .await
            .is_err()
    );
    assert!(draft_voices(&db, online(saved.revision)).await.is_err());
    assert_eq!(
        service.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    service.set_nonblocking(false).unwrap();
    let revision = save_fixture(&db, online(saved.revision)).revision;
    let server = std::thread::spawn(move || {
        let mut stream = accept_request(&service);
        write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            FAKE_MP3.len()
        )
        .unwrap();
        stream.write_all(FAKE_MP3).unwrap();
        let voices = br#"{"voices":[{"id":"en-US-AvaNeural"},{"id":"en-US-AvaNeural"},{"id":"zh-CN-YunxiNeural"},{"id":"en-GB-SoniaNeural"},{"id":"invalid"}]}"#;
        for bytes in [&voices[..], b"{}"] {
            let (mut stream, _) = service.accept().unwrap();
            let mut request = BufReader::new(&stream).lines();
            assert_eq!(
                request.next().unwrap().unwrap(),
                "GET /proxy/v1/voices?language=en HTTP/1.1"
            );
            for line in request {
                if line.unwrap().is_empty() {
                    break;
                }
            }
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                bytes.len()
            )
            .unwrap();
            stream.write_all(bytes).unwrap();
        }
    });
    assert_eq!(
        preview_audio(&db, online(revision), None, false, read_key)
            .await
            .unwrap(),
        FAKE_MP3
    );
    assert_eq!(
        draft_voices(&db, online(revision)).await.unwrap(),
        ["en-GB-SoniaNeural", "en-US-AvaNeural"]
    );
    assert!(draft_voices(&db, online(revision))
        .await
        .unwrap_err()
        .contains("音色列表格式"));
    server.join().unwrap();
}

/// NET-06 两种接口都需检查已声明的大小和分块传输的真实累计值。
#[tokio::test]
async fn enforces_limits_on_declared_and_chunked_responses() {
    use std::io::Write;
    let service = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", service.local_addr().unwrap());
    let db = configured_database(&url);
    let endpoint = normalize_endpoint(&url).unwrap().unwrap();
    let server = std::thread::spawn(move || {
        let mut voices = br#"{"voices":[]}"#.to_vec();
        voices.resize(512 * 1024, b' ');
        for bytes in [mp3_with_len(2 * 1024 * 1024), voices] {
            let mut valid = accept_request(&service);
            write!(
                valid,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                bytes.len()
            )
            .unwrap();
            valid.write_all(&bytes).unwrap();
            let mut declared = accept_request(&service);
            write!(
                declared,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                bytes.len() + 1
            )
            .unwrap();
            let mut chunked = accept_request(&service);
            write!(chunked, "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n{:x}\r\n", bytes.len()).unwrap();
            chunked.write_all(&bytes).unwrap();
            chunked.write_all(b"\r\n1\r\nx\r\n0\r\n\r\n").unwrap();
        }
        let mut bad = accept_request(&service);
        bad.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 6\r\nConnection: close\r\n\r\n<html>")
            .unwrap();
    });
    let get_audio =
        || transport::synthesize(endpoint.clone(), None, "apple", "en-US-AvaNeural", 0.9);
    assert_eq!(get_audio().await.unwrap().len(), 2 * 1024 * 1024);
    for _ in 0..2 {
        assert!(get_audio().await.unwrap_err().contains("响应过大"));
    }
    assert!(transport::list_voices(endpoint.clone(), None)
        .await
        .unwrap()
        .is_empty());
    for _ in 0..2 {
        assert!(transport::list_voices(endpoint.clone(), None)
            .await
            .unwrap_err()
            .contains("响应过大"));
    }
    assert!(
        synthesize_audio(&db, "apple", &Kind::Word, false, false, None, None)
            .await
            .unwrap_err()
            .contains("MP3")
    );
    assert!(
        synthesize_audio(&db, "apple", &Kind::Word, false, true, None, None)
            .await
            .unwrap()
            .is_empty()
    );
    server.join().unwrap();
}

/// 切离线后同时丢弃已派发请求的音频、普通错误和可触发重试的错误。
#[tokio::test]
async fn discards_late_success_error_and_throttle_after_saving_local() {
    use std::{
        io::Write,
        sync::{mpsc, Arc},
        time::Duration,
    };

    for (status, body) in [
        ("200 OK", FAKE_MP3),
        ("500 Server Error", &[][..]),
        ("429 Too Many Requests", &[][..]),
    ] {
        let service = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base_url = format!("http://{}", service.local_addr().unwrap());
        let db = Arc::new(configured_database(&base_url));
        let revision = settings::revision(&connection(&db).unwrap()).unwrap();
        let seen = Arc::new(tokio::sync::Notify::new());
        let (release, issued) = mpsc::channel();
        let mock = std::thread::spawn({
            let seen = Arc::clone(&seen);
            move || {
                let mut stream = accept_request(&service);
                seen.notify_one();
                issued.recv_timeout(Duration::from_secs(5)).unwrap();
                write!(
                    stream,
                    "HTTP/1.1 {status}\r\nRetry-After: 7\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len(),
                )
                .unwrap();
                stream.write_all(body).unwrap();
            }
        });
        let mut task = tokio::spawn({
            let db = Arc::clone(&db);
            async move {
                synthesize_audio(
                    &db,
                    "apple",
                    &Kind::Word,
                    false,
                    false,
                    Some(revision),
                    Some("æ"),
                )
                .await
            }
        });
        tokio::select! {
            () = seen.notified() => {}
            result = &mut task => panic!("合成请求未到达模拟服务: {result:?}"),
        }
        save_fixture(&db, local_draft(revision));
        release.send(()).unwrap();
        assert_eq!(task.await.unwrap().unwrap_err(), settings::STALE_REVISION);
        let connection = connection(&db).unwrap();
        let count: u32 = connection
            .query_row(
                "SELECT count(*) FROM sqlite_schema WHERE name = 'speech_cache'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(count, 0);
        mock.join().unwrap();
    }
}

/// 网络请求期间凭据版本变化时丢弃旧结果，不写入过期缓存。
#[tokio::test]
async fn discards_cache_write_when_credential_revision_changes() {
    use std::{
        io::Write,
        net::TcpListener,
        sync::{mpsc, Arc},
        thread,
        time::Duration,
    };

    let service = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = service.local_addr().unwrap();
    let request_seen = Arc::new(tokio::sync::Notify::new());
    let request_seen_by_server = Arc::clone(&request_seen);
    let (release_tx, release_rx) = mpsc::channel();
    let mock = thread::spawn(move || {
        let mut stream = accept_request(&service);
        request_seen_by_server.notify_one();
        release_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Type: audio/mpeg\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            FAKE_MP3.len()
        )
        .unwrap();
        stream.write_all(FAKE_MP3).unwrap();
    });

    let database = Arc::new(configured_database(&format!("http://{address}")));
    let old_key = {
        let connection = database.0.lock().unwrap();
        connection.execute_batch(CACHE_SCHEMA).unwrap();
        current_cache_key(&connection, &Kind::Word, false, "apple").unwrap()
    };
    let mut task = tokio::spawn({
        let database = Arc::clone(&database);
        async move { synthesize_audio(&database, "apple", &Kind::Word, false, false, None, None).await }
    });
    tokio::select! {
        () = request_seen.notified() => {}
        result = &mut task => panic!("合成请求未到达模拟服务: {result:?}"),
    }
    {
        let connection = database.0.lock().unwrap();
        connection
            .execute(
                "UPDATE speech_settings SET credential_slot = 'next-credential' WHERE id = 1",
                [],
            )
            .unwrap();
    }
    release_tx.send(()).unwrap();
    let audio = task.await.unwrap().unwrap();
    assert_eq!(audio, FAKE_MP3);
    let connection = database.0.lock().unwrap();
    assert!(read_cache(&connection, &old_key).is_none());
    let count: i64 = connection
        .query_row("SELECT COUNT(*) FROM speech_cache", [], |row| row.get(0))
        .unwrap();
    assert_eq!(count, 0);
    drop(connection);
    mock.join().unwrap();
}

/// 合成时返回限流秒数，试听与音色列表仅展示中文原因。
#[tokio::test]
async fn formats_retry_after_for_synthesis_and_human_for_preview_and_voices() {
    use std::io::Write;
    let service = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = normalize_endpoint(&format!("http://{}", service.local_addr().unwrap()))
        .unwrap()
        .unwrap();
    let mock = std::thread::spawn(move || {
        for header in [
            "Retry-After: 7\r\n",
            "",
            "Retry-After: later\r\n",
            "Retry-After: Fri, 25 Dec 2026 10:00:02 GMT\r\n",
            "",
            "",
        ] {
            let mut stream = accept_request(&service);
            write!(stream, "HTTP/1.1 429 Too Many Requests\r\n{header}Content-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
        }
    });
    for retry_after in ["7", "1", "1", "Fri, 25 Dec 2026 10:00:02 GMT"] {
        let error = transport::synthesize(endpoint.clone(), None, "apple", "en-US-AvaNeural", 0.9)
            .await
            .unwrap_err();
        assert_eq!(
            error,
            format!("429:{retry_after}:语音服务请求过多，请稍后重试。")
        );
    }
    let preview =
        transport::synthesize_preview(endpoint.clone(), None, SAMPLE, "en-US-AvaNeural", 1.0)
            .await
            .unwrap_err();
    assert_eq!(preview, "语音服务请求过多，请稍后重试。");
    let voices = transport::list_voices(endpoint, None).await.unwrap_err();
    assert_eq!(voices, "语音服务请求过多，请稍后重试。");
    mock.join().unwrap();
}

/// 声音响应拒绝错误页，音色列表仅暴露合法的英语选项。
#[test]
fn filters_unusable_service_responses() {
    assert!(transport::looks_like_mp3(FAKE_MP3));
    assert!(transport::looks_like_mp3(b"\xff\xfb\x90\x64"));
    assert!(!transport::looks_like_mp3(b"<html>proxy error</html>"));
    let json = br#"{"voices":[{"id":"en-US-AvaNeural"},{"id":"en-US-AvaNeural"},{"id":"zh-CN-YunxiNeural"},{"id":"en-GB-SoniaNeural"},{"id":"en-<script>"}]}"#;
    assert_eq!(
        transport::parse_voices(json).unwrap(),
        ["en-GB-SoniaNeural", "en-US-AvaNeural"]
    );
    assert!(transport::parse_voices(b"{}").is_err());
}

/// 使用回环假服务校验真实协议，验证带密钥的请求遇到重定向时立即停止。
#[tokio::test]
async fn sends_compatible_requests_without_following_redirects() {
    use std::{
        io::{BufRead, BufReader, Read, Write},
        net::TcpListener,
        thread,
        time::Duration,
    };

    let service = TcpListener::bind("127.0.0.1:0").unwrap();
    let redirect = TcpListener::bind("127.0.0.1:0").unwrap();
    redirect.set_nonblocking(true).unwrap();
    let target = redirect.local_addr().unwrap();
    let endpoint = normalize_endpoint(&format!("http://{}/edge", service.local_addr().unwrap()))
        .unwrap()
        .unwrap();

    let mock = thread::spawn(move || {
        for code in ["200 OK", "302 Found"] {
            let (mut stream, _) = service.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(4)))
                .unwrap();
            let mut reader = BufReader::new(&mut stream);
            let mut headers = Vec::new();
            loop {
                let mut line = String::new();
                let length = reader.read_line(&mut line).unwrap();
                assert!(length > 0);
                if line == "\r\n" {
                    break;
                }
                headers.push(line.trim_end().to_lowercase());
            }
            assert_eq!(headers[0], "post /edge/v1/audio/speech http/1.1");
            assert!(headers
                .iter()
                .any(|line| line == "authorization: bearer fake-tts-token"));
            let length: usize = headers
                .iter()
                .find_map(|line| line.strip_prefix("content-length: "))
                .unwrap()
                .parse()
                .unwrap();
            let mut body = vec![0; length];
            reader.read_exact(&mut body).unwrap();
            let body: serde_json::Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(
                body,
                serde_json::json!({
                    "model": "tts-1", "input": "apple", "voice": "en-GB-SoniaNeural",
                    "response_format": "mp3", "speed": 0.9
                })
            );
            if code.starts_with("200") {
                write!(stream, "HTTP/1.1 {code}\r\nContent-Type: audio/mpeg\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", FAKE_MP3.len()).unwrap();
                stream.write_all(FAKE_MP3).unwrap();
            } else {
                write!(stream, "HTTP/1.1 {code}\r\nLocation: http://{target}/elsewhere\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
            }
        }
    });

    let audio = transport::synthesize(
        endpoint.clone(),
        Some("fake-tts-token"),
        "apple",
        "en-GB-SoniaNeural",
        0.9,
    )
    .await
    .unwrap();
    assert_eq!(audio, FAKE_MP3);
    let error = transport::synthesize(
        endpoint,
        Some("fake-tts-token"),
        "apple",
        "en-GB-SoniaNeural",
        0.9,
    )
    .await
    .unwrap_err();
    assert!(error.contains("重定向"));
    assert!(!error.contains("fake-tts-token"));
    assert_eq!(
        redirect.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    mock.join().unwrap();
}
