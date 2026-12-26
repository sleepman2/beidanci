use super::transport::tests::{start_webdav, webdav_config};
use super::*;

/// 测试中的 Git 仓库独占临时目录，不访问真实账号和工作区。
struct GitFixture(std::path::PathBuf);

impl GitFixture {
    /// 准备远端和一条来自旧 Contents API 布局的历史提交。
    fn create() -> Self {
        let fixture = Self(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("target")
                .join(format!("beidanci-git-test-{}", Uuid::new_v4())),
        );
        std::fs::create_dir(&fixture.0).unwrap();
        fixture.git(&["init", "--bare", "--template=", "remote.git"]);
        fixture.git(&["init", "--template=", "--initial-branch=study", "seed"]);
        fixture
    }

    /// Git 命令在隔离目录中执行，只将测试输出用于失败定位。
    fn git(&self, args: &[&str]) -> String {
        let output = std::process::Command::new("git")
            .current_dir(&self.0)
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap()
    }

    /// 将同步驱动指向本地裸仓库，生产入口仍仅接收 HTTPS 和 SSH。
    async fn open(&self) -> Remote {
        Remote::Git(
            GitRemote::open_local(
                self.0.join("remote.git").to_str().unwrap(),
                "study",
                "我的词本/sync",
            )
            .await
            .unwrap(),
        )
    }
}

impl Drop for GitFixture {
    /// 删除用例独占的仓库及其中的模拟学习记录。
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// 用真实 Git 验证旧目录可继续使用，整批发布是一条提交，陈旧分支不能覆盖新提交。
#[tokio::test]
async fn git_reads_existing_archive_and_publishes_atomically() {
    let repo = GitFixture::create();
    let initial = json!({"tasks": [], "active": null, "mastered": ["apple"]});
    let mut blocks = archive::Blocks::new();
    let manifest = archive::Manifest::pack(initial.clone(), &mut blocks).unwrap();
    let seed = repo.0.join("seed");
    let path = seed.join("我的词本/sync");
    std::fs::create_dir_all(&path).unwrap();
    std::fs::write(seed.join("notes.txt"), b"repository notes").unwrap();
    for (id, raw) in blocks {
        std::fs::write(
            path.join(format!("{id}.gz")),
            archive::compress(&raw).unwrap(),
        )
        .unwrap();
    }
    std::fs::write(
        path.join("manifest.json"),
        serde_json::to_vec(&manifest).unwrap(),
    )
    .unwrap();
    repo.git(&["-C", "seed", "add", "."]);
    repo.git(&[
        "-C",
        "seed",
        "-c",
        "user.name=Sync tests",
        "-c",
        "user.email=sync@example.invalid",
        "commit",
        "-m",
        "旧版同步数据",
    ]);
    repo.git(&["-C", "seed", "push", "../remote.git", "study"]);

    let a = repo.open().await;
    let b = repo.open().await;
    let a_head = Head::read(&a).await.unwrap();
    let b_head = Head::read(&b).await.unwrap();
    assert_eq!(a_head.download(&a, &Value::Null).await.unwrap(), initial);
    let next = json!({"tasks": [], "active": null, "mastered": ["apple", "pear"]});
    let fingerprint = a_head.publish(&a, next.clone()).await.unwrap();
    let theirs = json!({"tasks": [], "active": null, "mastered": ["apple", "plum"]});
    assert_eq!(b_head.publish(&b, theirs).await.unwrap_err(), "conflict");
    assert_eq!(
        repo.git(&["-C", "remote.git", "rev-list", "--count", "study"])
            .trim(),
        "2"
    );
    assert_eq!(
        repo.git(&["-C", "remote.git", "show", "study:notes.txt"]),
        "repository notes"
    );

    let next_remote = repo.open().await;
    let next_head = Head::read(&next_remote).await.unwrap();
    assert_eq!(next_head.fingerprint().unwrap().unwrap(), fingerprint);
    assert_eq!(
        next_head.download(&next_remote, &initial).await.unwrap(),
        next
    );
    let merged = json!({"tasks": [], "active": null, "mastered": ["apple", "pear", "plum"]});
    next_head
        .publish(&next_remote, merged.clone())
        .await
        .unwrap();
    let finished = repo.open().await;
    let finished_head = Head::read(&finished).await.unwrap();
    assert_eq!(
        finished_head.download(&finished, &next).await.unwrap(),
        merged
    );
}

/// 空仓库的第一次同步创建分支，另一个同样从空仓库读取的设备应遇到冲突。
#[tokio::test]
async fn git_creates_first_branch_once() {
    let repo = GitFixture::create();
    let a = repo.open().await;
    let b = repo.open().await;
    let a_head = Head::read(&a).await.unwrap();
    let b_head = Head::read(&b).await.unwrap();
    let initial = json!({"tasks": [], "active": null, "mastered": ["apple"]});
    a_head.publish(&a, initial).await.unwrap();
    let alternate = json!({"tasks": [], "active": null, "mastered": ["pear"]});
    assert_eq!(b_head.publish(&b, alternate).await.unwrap_err(), "conflict");
    assert_eq!(
        repo.git(&["-C", "remote.git", "rev-list", "--count", "study"])
            .trim(),
        "1"
    );
}

/// 两台设备从同一基线分别提交，较晚上传的旧版本必须失败，重新下载后可以合并。
#[tokio::test]
async fn two_databases_share_one_versioned_remote() {
    let (server, _state) = start_webdav();
    let config = webdav_config(&format!("{}/dav/", server.origin()));
    let remote = transport::Remote::new(config, "secret".into()).unwrap();
    remote.test().await.unwrap();
    let remote = Remote::Http(remote);
    let mut first = Connection::open_in_memory().unwrap();
    let mut second = Connection::open_in_memory().unwrap();
    crate::storage::init(&first).unwrap();
    crate::storage::init(&second).unwrap();
    let target = "sync-test";
    first
        .execute("INSERT INTO mastered(word_key) VALUES ('apple')", [])
        .unwrap();
    let a = store::read(&mut first, target).unwrap();
    let initial = Head::read(&remote).await.unwrap();
    assert!(initial
        .download(&remote, &Value::Null)
        .await
        .unwrap()
        .is_null());
    let fingerprint = initial
        .publish(&remote, a["snapshot"].clone())
        .await
        .unwrap();
    store::apply(
        &mut first,
        target,
        a["revision"].as_i64().unwrap(),
        a["snapshot"].clone(),
        &fingerprint,
    )
    .unwrap();
    let stale = Head::read(&remote).await.unwrap();
    assert_eq!(stale.fingerprint().unwrap().unwrap(), fingerprint);
    let incoming = stale.download(&remote, &Value::Null).await.unwrap();
    let b = store::read(&mut second, target).unwrap();
    store::apply(
        &mut second,
        target,
        b["revision"].as_i64().unwrap(),
        incoming.clone(),
        &fingerprint,
    )
    .unwrap();
    let b = store::read(&mut second, target).unwrap();
    assert_eq!(b["snapshot"], a["snapshot"]);
    first
        .execute("INSERT INTO mastered(word_key) VALUES ('pear')", [])
        .unwrap();
    second
        .execute("INSERT INTO mastered(word_key) VALUES ('plum')", [])
        .unwrap();
    let a = store::read(&mut first, target).unwrap();
    let b = store::read(&mut second, target).unwrap();
    let latest = Head::read(&remote).await.unwrap();
    latest
        .publish(&remote, a["snapshot"].clone())
        .await
        .unwrap();
    assert_eq!(
        stale
            .publish(&remote, b["snapshot"].clone())
            .await
            .unwrap_err(),
        "conflict"
    );
    let updated = Head::read(&remote).await.unwrap();
    let mut merged = updated.download(&remote, &incoming).await.unwrap();
    assert_eq!(merged["mastered"], json!(["apple", "pear"]));
    // 三方合并本身在前端测试，后端验证重新提交和基线一致性。
    merged["mastered"]
        .as_array_mut()
        .unwrap()
        .push(json!("plum"));
    let fingerprint = updated.publish(&remote, merged.clone()).await.unwrap();
    let head = Head::read(&remote).await.unwrap();
    for (conn, state) in [(&mut first, a), (&mut second, b)] {
        let latest = head.download(&remote, &state["base"]).await.unwrap();
        store::apply(
            conn,
            target,
            state["revision"].as_i64().unwrap(),
            latest,
            &fingerprint,
        )
        .unwrap();
        assert!(store::confirm_unchanged(conn, target, &fingerprint).unwrap());
        let result = store::read(conn, target).unwrap();
        assert_eq!(result["snapshot"], merged);
        assert_eq!(result["base"], merged);
        assert_eq!(result["pending"], 0);
    }
}

/// 恢复点按目标独立保留，网络重试不占用重复位置。
#[test]
fn backups_are_scoped_and_recoverable() {
    let conn = Connection::open_in_memory().unwrap();
    crate::storage::init(&conn).unwrap();
    for n in 0..8 {
        let record = json!({"mastered":[format!("word{n}")]});
        backup(&conn, "one", &record).unwrap();
        backup(&conn, "one", &record).unwrap();
    }
    assert_eq!(history(&conn, "one").unwrap().len(), 6);
    assert!(history(&conn, "two").unwrap().is_empty());
    let bytes: Vec<u8> = conn
        .query_row(
            "SELECT data FROM sync_history ORDER BY at DESC,rowid DESC LIMIT 1",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(
        archive::restore(&bytes).unwrap()["mastered"],
        json!(["word7"])
    );
}
