use super::*;

/// 测试只用可识别的假 MP3 标头。
const FAKE_MP3: &[u8] = b"ID3\x04\0\0\0\0\0\0";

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
