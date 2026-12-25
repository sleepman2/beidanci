use super::*;

/// 测试只用可识别的假 MP3 标头。
const FAKE_MP3: &[u8] = b"ID3\x04\0\0\0\0\0\0";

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
        "baseUrl": base_url, "voice": "en-US-AvaNeural",
        "wordSpeed": 0.9, "sentenceSpeed": 1.0, "autoWord": false, "autoSentence": false,
        "key": null, "clearKey": false
    }))
    .unwrap();
    settings::save(&mut connection, draft).unwrap();
    Database(std::sync::Mutex::new(connection))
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
    settings::save(&mut connection, draft).unwrap();
    let enabled: bool = connection
        .query_row("SELECT enabled FROM speech_settings WHERE id = 1", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert!(enabled);
    let view = serde_json::to_value(settings::load(&connection).unwrap().view()).unwrap();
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
    settings::save(&mut connection, draft).unwrap();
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
    let view = serde_json::to_value(saved.view()).unwrap();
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
    assert!(synthesize_audio(&database, "", &Kind::Word, true, false)
        .await
        .unwrap()
        .is_empty());
    assert!(
        synthesize_audio(&database, "apple", &Kind::Word, false, true)
            .await
            .unwrap()
            .is_empty()
    );
    {
        let connection = database.0.lock().unwrap();
        let key = current_cache_key(&connection, &Kind::Word, false, "apple").unwrap();
        write_cache(&connection, &key, FAKE_MP3);
    }
    assert_eq!(
        synthesize_audio(&database, "apple", &Kind::Word, false, true)
            .await
            .unwrap(),
        FAKE_MP3
    );
    assert_eq!(
        service.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}

/// 读完回环请求再发送响应，避免连接关闭时丢失尚未接收的正文。
fn accept_request(service: &std::net::TcpListener) -> std::net::TcpStream {
    use std::io::{BufRead, BufReader, Read};
    let (mut stream, _) = service.accept().unwrap();
    stream
        .set_read_timeout(Some(std::time::Duration::from_secs(4)))
        .unwrap();
    let mut reader = BufReader::new(&mut stream);
    let mut length = 0;
    for line in reader.by_ref().lines() {
        let line = line.unwrap();
        if line.is_empty() {
            break;
        }
        if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length: ") {
            length = value.parse().unwrap();
        }
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).unwrap();
    stream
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
        current_cache_key(&connection, &Kind::Word, false, "apple").unwrap()
    };
    let mut task = tokio::spawn({
        let database = Arc::clone(&database);
        async move { synthesize_audio(&database, "apple", &Kind::Word, false, false).await }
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
