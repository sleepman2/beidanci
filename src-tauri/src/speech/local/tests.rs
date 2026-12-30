use super::*;

/// 创建只用于并发测试的引擎，避免进程级缓存互相影响。
fn engine() -> &'static Engine {
    Box::leak(Box::new(Engine::new()))
}

/// 构造带正常边界、固定版本的本地请求。
fn request(text: &str) -> Key {
    Key {
        pack: PackIdentity {
            version: "pico-test",
            voice: "eleanor",
        },
        revision: 0,
        text: text.into(),
        hint: None,
        speed: 1f32.to_bits(),
    }
}

/// 编码一段有效 PCM，供测试缓存中保存的真实字节序列。
fn audio() -> Arc<Vec<u8>> {
    let mut wav = vec![0; wave::HEADER_BYTES];
    wave::append(&mut wav, &[0.3; 600], &[1]).unwrap();
    Arc::new(wave::finish(wav).unwrap())
}

#[tokio::test]
/// QUE-01 / IPC-02：只查未命中缓存或读到已缓存音频时，不等待被占用的会话。
async fn cache_read_bypasses_busy_session() {
    let engine = engine();
    let cached = audio();
    {
        let key = request("sister");
        let mut state = engine.state();
        state.pack = Some(key.pack);
        state.store(key, Arc::clone(&cached));
    }
    let busy = engine.session.lock().await;
    let result = tokio::time::timeout(
        Duration::from_secs(1),
        engine.generate(request("sister"), false, false),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(&result, cached.as_ref());
    let miss = engine
        .generate(request("teacher"), true, false)
        .await
        .unwrap();
    assert!(miss.is_empty());
    assert_eq!(engine.state().cache.len(), 1);
    drop(busy);
}

#[tokio::test]
/// QUE-10：过期等待者不加载或写入会话，旧版本迟到请求也直接失败。
async fn queued_request_cannot_cross_invalidation() {
    let engine = engine();
    let key = request("apple");
    engine.state().pack = Some(key.pack);
    let busy = engine.session.lock().await;
    let queued = engine.generate(key, false, false);
    tokio::pin!(queued);
    tokio::select! {
        biased;
        result = &mut queued => panic!("等待者过早完成：{result:?}"),
        _ = std::future::ready(()) => {},
    }
    {
        let mut state = engine.state();
        state.min_revision = 1;
        engine.reset(&mut state);
    }
    drop(busy);
    assert_eq!(queued.await, Err(STALE.into()));
    assert_eq!(
        engine.generate(request("apple"), false, false).await,
        Err(STALE.into())
    );
    assert!(engine.state().cache.is_empty());
}

#[tokio::test]
/// MEM-02/03：释放等待会话结束，期间命中延期，最终清空缓存。
async fn idle_release_waits_for_session_and_rechecks_deadline() {
    let engine = engine();
    let cached = audio();
    {
        let key = request("apple");
        let mut state = engine.state();
        state.pack = Some(key.pack);
        state.store(key, Arc::clone(&cached));
        state.idle_until = Some(Instant::now());
    }
    let busy = engine.session.lock().await;
    let release = tokio::spawn(engine.release_idle());
    let playback = engine
        .generate(request("apple"), false, false)
        .await
        .unwrap();
    assert_eq!(&playback, cached.as_ref());
    drop(busy);
    assert_eq!(engine.state().cache.len(), 1);
    {
        let mut state = engine.state();
        state.idle_until = Some(Instant::now());
        engine.wake.notify_one();
    }
    tokio::time::timeout(Duration::from_secs(1), release)
        .await
        .unwrap()
        .unwrap();
    assert!(engine
        .generate(request("apple"), true, false)
        .await
        .unwrap()
        .is_empty());
    assert!(engine.state().idle_until.is_none());
}

#[test]
/// QUE-07：版本、音色、读音提示、文本和实际语速分别参与缓存身份。
fn cache_distinguishes_voice_identity_and_preview() {
    let engine = engine();
    let mut state = engine.state();
    state.store(request("read"), audio());

    let mut other = request("read");
    other.pack.version = "pico-test-2";
    assert!(state.read(&other, false).is_none());

    let mut other = request("read");
    other.pack.voice = "other";
    assert!(state.read(&other, false).is_none());

    let mut other = request("read");
    other.hint = Some("rɛd".into());
    assert!(state.read(&other, false).is_none());

    let mut other = request("read");
    other.speed = 2f32.to_bits();
    assert!(state.read(&other, false).is_none());

    let mut other = request("read");
    other.revision = 1;
    assert!(state.read(&other, false).is_none());

    assert!(state.read(&request("reed"), false).is_none());
    assert!(state.read(&request("read"), true).is_none());
    assert!(state.read(&request("read"), false).is_some());
}

#[test]
/// QUE-08：分别触发条数和字节淘汰，超大条目不会挤掉任何现有缓存。
fn cache_evicts_in_insertion_order_under_both_limits() {
    let engine = engine();
    let cached = audio();
    let mut state = engine.state();
    for index in 0..CACHE_ENTRIES + 1 {
        state.store(request(&index.to_string()), Arc::clone(&cached));
    }
    assert_eq!(state.cache.len(), CACHE_ENTRIES);
    assert!(state.read(&request("0"), false).is_none());
    assert!(state.read(&request("1"), false).is_some());

    let mut wav = vec![0; wave::HEADER_BYTES];
    let long = vec![0.3; 900 * 600];
    wave::append(&mut wav, &long, &[899, 1]).unwrap();
    let long = Arc::new(wave::finish(wav).unwrap());
    state.store(request("long first"), Arc::clone(&long));
    state.store(request("long second"), long);
    assert_eq!(state.cache.len(), 1);
    assert_eq!(state.cache[0].0.text, "long second");

    let mut wav = vec![0; wave::HEADER_BYTES];
    wave::append(&mut wav, &vec![0.3; 1_800 * 600], &[1_799, 1]).unwrap();
    state.store(request("oversized"), Arc::new(wave::finish(wav).unwrap()));
    assert_eq!(state.cache.len(), 1);
    assert_eq!(state.cache[0].0.text, "long second");
}
