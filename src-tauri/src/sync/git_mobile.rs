use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use base64::Engine;
use git2::{
    AutotagOption, CertificateCheckStatus, Cred, CredentialType, Direction, ErrorCode,
    FetchOptions, FetchPrune, FileMode, ObjectFormat, Oid, ProxyOptions, PushOptions, PushUpdate,
    RemoteCallbacks, RemoteRedirect, Repository, RepositoryInitOptions, Signature, Tree,
};
use serde::Deserialize;
use std::sync::OnceLock;

/// 每次网络操作都有上限，与桌面传输保持一致。
const TIMEOUT: Duration = Duration::from_secs(45);
/// Git 与其他驱动使用同样的单文件大小限制。
const MAX_FILE_BYTES: usize = 700 * 1024;
/// 提交身份与桌面端生成的同步提交一致。
const COMMIT_NAME: &str = "拾词";
/// 提交身份与桌面端生成的同步提交一致。
const COMMIT_EMAIL: &str = "sync@beidanci.local";
/// 提交说明与桌面端生成的同步提交一致。
const COMMIT_MESSAGE: &str = "拾词同步学习进度";
/// Git 仓库位于 Android 私有缓存区，启动时只记录路径，离线学习无需初始化网络库。
static CACHE: OnceLock<PathBuf> = OnceLock::new();

/// 仅首次同步时加载 libgit2 全局配置，后续操作共享相同的证书与超时。
static NETWORK: OnceLock<Result<(), String>> = OnceLock::new();

/// 应用初始化后，Git 同步只在该目录内创建独立仓库。
pub(crate) fn init(cache: PathBuf) {
    let _ = CACHE.set(cache);
}

/// Android 的系统证书目录不使用 OpenSSL 默认的文件布局，导出受信任的根证书供其校验。
fn configure_network(cache: &Path) -> Result<(), String> {
    let mut pem = String::new();
    for certificate in webpki_root_certs::TLS_SERVER_ROOT_CERTS {
        pem.push_str("-----BEGIN CERTIFICATE-----\n");
        pem.push_str(&base64::engine::general_purpose::STANDARD.encode(certificate));
        pem.push_str("\n-----END CERTIFICATE-----\n");
    }
    let roots = cache.join("git-roots.pem");
    std::fs::write(&roots, pem).map_err(|_| "无法准备 Git 证书，检查缓存空间后重试。")?;
    // 所有入口先等待同一个 OnceLock 完成，配置期间没有其他线程调用 libgit2。
    unsafe {
        git2::opts::set_server_connect_timeout_in_milliseconds(8_000)
            .and_then(|_| git2::opts::set_server_timeout_in_milliseconds(45_000))
            .and_then(|_| git2::opts::set_ssl_cert_file(roots.as_path()))
    }
    .map_err(|_| "无法初始化 Git 网络与证书校验。".to_string())
}

/// 已校验的 SSH 私钥凭据与明确指定的主机公钥摘要。
#[derive(Clone)]
struct SshAuth {
    /// 连接地址中的登录用户名。
    username: String,
    /// PEM 或 OpenSSH 格式私钥正文。
    private_key: String,
    /// 可选的私钥口令。
    passphrase: Option<String>,
    /// 用户在设置中明确确认的 SHA256 指纹原始字节。
    fingerprint: [u8; 32],
}

/// 按地址协议选择的认证方式。
#[derive(Clone)]
enum Auth {
    /// HTTPS 使用账号与令牌。
    Https(HttpsSecret),
    /// SSH 使用私钥并校验主机密钥。
    Ssh(SshAuth),
}

/// 本轮独占裸仓库和读到的分支版本，不触碰用户工作树或应用数据库。
pub(super) struct GitRemote {
    /// 本轮创建的临时裸仓库目录，结束后清理。
    directory: PathBuf,
    /// 不含任何凭据的克隆地址。
    url: String,
    /// 本轮读写的完整远端引用。
    branch: String,
    /// 仓库内的同步目录，已规范化为斜杠分隔。
    prefix: String,
    /// 读取时的分支顶端，首次创建分支时没有父提交。
    head: Option<Oid>,
    /// 只在认证和证书校验回调中使用的凭据。
    auth: Auth,
}

/// 网络回调开始或恢复前检查统一截止时间，避免阻塞调用无限等待。
fn check_deadline(deadline: Instant) -> Result<(), String> {
    if Instant::now() >= deadline {
        Err("Git 操作超时，请检查网络后重试。".into())
    } else {
        Ok(())
    }
}

/// 构造带统一凭据、证书校验和超时检查的网络回调。
fn callbacks<'a>(auth: &'a Auth, deadline: Instant) -> RemoteCallbacks<'a> {
    let mut callbacks = RemoteCallbacks::new();
    let mut attempted = false;
    callbacks.credentials(move |_url, username_from_url, allowed| {
        check_deadline(deadline).map_err(|message| git2::Error::from_str(&message))?;
        if attempted {
            return Err(git2::Error::from_str("authentication failed"));
        }
        attempted = true;
        match auth {
            Auth::Https(https) => {
                if !allowed.contains(CredentialType::USER_PASS_PLAINTEXT) {
                    return Err(git2::Error::from_str("Git HTTPS 认证方式不受支持。"));
                }
                Cred::userpass_plaintext(&https.username, &https.token)
            }
            Auth::Ssh(ssh) => {
                let username = username_from_url.unwrap_or(&ssh.username);
                if username != ssh.username || !allowed.contains(CredentialType::SSH_MEMORY) {
                    return Err(git2::Error::from_str("Git SSH 认证方式不受支持。"));
                }
                Cred::ssh_key_from_memory(
                    username,
                    None,
                    &ssh.private_key,
                    ssh.passphrase.as_deref(),
                )
            }
        }
    });
    callbacks.certificate_check(move |certificate, _hostname| {
        check_deadline(deadline).map_err(|message| git2::Error::from_str(&message))?;
        match auth {
            Auth::Https(_) => Ok(CertificateCheckStatus::CertificatePassthrough),
            Auth::Ssh(ssh) => {
                let actual = certificate
                    .as_hostkey()
                    .and_then(|key| key.hash_sha256())
                    .ok_or_else(|| git2::Error::from_str("Git SSH 主机密钥格式不受支持。"))?;
                if actual != &ssh.fingerprint {
                    return Err(git2::Error::from_str("Git SSH 主机指纹不匹配。"));
                }
                Ok(CertificateCheckStatus::CertificateOk)
            }
        }
    });
    callbacks.transfer_progress(move |_progress| Instant::now() < deadline);
    callbacks.sideband_progress(move |_data| Instant::now() < deadline);
    callbacks
}

/// 使用自动代理配置，并保留 libgit2 对远端证书的默认校验。
fn proxy<'a>() -> ProxyOptions<'a> {
    let mut options = ProxyOptions::new();
    options.auto();
    options
}

/// 创建使用指定对象格式的裸仓库，不加载用户全局模板或 Git 钩子。
fn init_bare(path: &Path, format: ObjectFormat) -> Result<Repository, String> {
    let mut options = RepositoryInitOptions::new();
    options
        .bare(true)
        .no_reinit(true)
        .external_template(false)
        .object_format(format);
    Repository::init_opts(path, &options)
        .map_err(|_| "无法创建 Git 临时仓库，请检查应用缓存空间。".into())
}

/// 只从公告引用中读取目标分支，区分分支不存在和网络、认证错误。
fn advertised_tip(remote: &mut git2::Remote<'_>, branch: &str) -> Result<Option<Oid>, String> {
    let heads = remote
        .list()
        .map_err(|error| transfer_error(&error, "无法读取 Git 仓库，请检查克隆地址和访问权限。"))?;
    Ok(heads
        .iter()
        .find(|head| head.name() == branch)
        .map(|head| head.oid()))
}

/// 将 libgit2 错误分类为固定的脱敏提示，不包含 URL、服务端消息或凭据。
fn transfer_error(error: &git2::Error, fallback: &str) -> String {
    let message = error.message().to_ascii_lowercase();
    if message.contains("指纹")
        || message.contains("fingerprint")
        || message.contains("host key")
        || message.contains("hostkey")
    {
        "Git SSH 主机指纹校验失败，请核对服务器公钥摘要。".into()
    } else if message.contains("authentication")
        || message.contains("credentials")
        || message.contains("username")
        || message.contains("publickey")
        || message.contains("passphrase")
    {
        "Git 认证失败，请检查账号令牌或 SSH 密钥。".into()
    } else if message.contains("certificate") || message.contains("tls") || message.contains("ssl")
    {
        "Git TLS 证书校验失败，请检查系统时间、服务器证书和信任配置。".into()
    } else if message.contains("timeout") || message.contains("timed out") {
        "Git 操作超时，请检查网络后重试。".into()
    } else {
        fallback.into()
    }
}

/// 在独立后台线程执行阻塞的 libgit2 操作，异步任务只等待结果。
async fn blocking<T, F>(task: F) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, String> + Send + 'static,
{
    tokio::task::spawn_blocking(task)
        .await
        .map_err(|_| "Git 后台任务意外结束。".to_string())?
}

impl GitRemote {
    /// 读取分支浅快照，只接受 HTTPS 或 SSH，并显式校验账号或主机指纹。
    pub(super) async fn open(
        url: &str,
        branch: &str,
        path: &str,
        secret: &str,
    ) -> Result<Self, String> {
        let url = super::settings::git_endpoint(url)?;
        let branch = format!("refs/heads/{branch}");
        let prefix = path.to_owned();
        let auth = parse_auth(&url, secret)?;
        let cache = CACHE.get().ok_or("Git 缓存目录尚未初始化。")?;
        blocking(move || {
            std::fs::create_dir_all(cache).map_err(|_| "无法打开 Git 缓存。")?;
            NETWORK.get_or_init(|| configure_network(cache)).clone()?;
            let directory = cache.join(format!("beidanci-git-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir(&directory)
                .map_err(|_| "无法创建 Git 临时目录，请检查应用缓存空间。")?;
            let result = Self::open_in(&directory, url, branch, prefix, auth);
            if result.is_err() {
                let _ = std::fs::remove_dir_all(&directory);
            }
            result
        })
        .await
    }

    /// 在已创建的独占目录中完成握手、仓库初始化和浅抓取。
    fn open_in(
        directory: &Path,
        url: String,
        branch: String,
        prefix: String,
        auth: Auth,
    ) -> Result<Self, String> {
        let deadline = Instant::now() + TIMEOUT;
        let probe = init_bare(&directory.join("probe"), ObjectFormat::Sha1)?;
        let mut remote = probe
            .remote_anonymous(&url)
            .map_err(|_| "Git 克隆地址格式无效。")?;
        let mut connection = remote
            .connect_auth(
                Direction::Fetch,
                Some(callbacks(&auth, deadline)),
                Some(proxy()),
            )
            .map_err(|error| {
                transfer_error(&error, "无法读取 Git 仓库，请检查克隆地址和访问权限。")
            })?;
        let tip = advertised_tip(connection.remote(), &branch)?;
        // 新仓库或新分支没有提交可供推断，按服务器协商的对象格式创建本地仓库。
        let format = connection
            .remote()
            .object_format()
            .map_err(|_| "无法识别 Git 仓库对象格式。")?;
        drop(connection);
        drop(remote);
        drop(probe);
        let repository = init_bare(&directory.join("repo"), format)?;
        let head = if tip.is_some() {
            let mut options = FetchOptions::new();
            options
                .remote_callbacks(callbacks(&auth, deadline))
                .proxy_options(proxy())
                .depth(1)
                .download_tags(AutotagOption::None)
                .update_fetchhead(false)
                .prune(FetchPrune::Unspecified)
                .follow_redirects(RemoteRedirect::None);
            let mut remote = repository
                .remote_anonymous(&url)
                .map_err(|_| "Git 克隆地址格式无效。")?;
            let refspec = format!("+{branch}:refs/beidanci/head");
            remote
                .fetch(&[refspec], Some(&mut options), None)
                .map_err(|error| {
                    transfer_error(&error, "无法读取 Git 仓库，请检查克隆地址和访问权限。")
                })?;
            let fetched = repository
                .refname_to_id("refs/beidanci/head")
                .map_err(|_| "Git 未返回指定分支。")?;
            if Some(fetched) != tip {
                return Err("Git 分支在读取期间发生变化，请重试。".into());
            }
            Some(fetched)
        } else {
            None
        };
        Ok(Self {
            directory: directory.to_owned(),
            url,
            branch,
            prefix,
            head,
            auth,
        })
    }

    /// 读取当前快照中的普通文件，拒绝符号链接、子模块和超大对象。
    pub(super) async fn get(&self, key: &str) -> Result<Option<(Vec<u8>, String)>, String> {
        let Some(head) = self.head else {
            return Ok(None);
        };
        validate_key(key)?;
        let directory = self.directory.clone();
        let path = format!("{}/{}", self.prefix, key);
        blocking(move || {
            let repository = Repository::open(directory.join("repo"))
                .map_err(|_| "无法打开 Git 临时仓库，请检查应用缓存。".to_string())?;
            let commit = repository
                .find_commit(head)
                .map_err(|_| "Git 提交快照无效。".to_string())?;
            let tree = commit
                .tree()
                .map_err(|_| "Git 提交快照无效。".to_string())?;
            let entry = match tree.get_path(Path::new(&path)) {
                Ok(entry) => entry,
                Err(error) if error.code() == ErrorCode::NotFound => return Ok(None),
                Err(_) => return Err("Git 文件树无效。".into()),
            };
            if !matches!(entry.filemode_raw(), 0o100644 | 0o100755) {
                return Err("Git 同步文件必须为普通文件。".into());
            }
            let blob = entry
                .to_object(&repository)
                .and_then(|object| object.peel_to_blob())
                .map_err(|_| "Git 同步文件必须为普通文件。".to_string())?;
            if blob.size() >= MAX_FILE_BYTES {
                return Err("Git 同步文件过大或格式无效。".into());
            }
            Ok(Some((blob.content().to_vec(), blob.id().to_string())))
        })
        .await
    }

    /// 把数据块和清单做成一条快进提交；分支顶端任何变化都让上层重新比较。
    pub(super) async fn publish(&self, files: Vec<(String, Vec<u8>)>) -> Result<(), String> {
        for (key, bytes) in &files {
            validate_key(key)?;
            if bytes.len() >= MAX_FILE_BYTES {
                return Err("Git 同步文件超过大小限制。".into());
            }
        }
        let directory = self.directory.clone();
        let url = self.url.clone();
        let branch = self.branch.clone();
        let prefix = self.prefix.clone();
        let head = self.head;
        let auth = self.auth.clone();
        blocking(move || {
            Self::publish_blocking(&directory, &url, &branch, &prefix, head, &auth, files)
        })
        .await
    }

    /// 在阻塞线程中构造提交、核对远端分支顶端并推送，只有远端确认成功才返回。
    fn publish_blocking(
        directory: &Path,
        url: &str,
        branch: &str,
        prefix: &str,
        head: Option<Oid>,
        auth: &Auth,
        files: Vec<(String, Vec<u8>)>,
    ) -> Result<(), String> {
        let deadline = Instant::now() + TIMEOUT;
        let repository = Repository::open(directory.join("repo"))
            .map_err(|_| "无法打开 Git 临时仓库，请检查应用缓存。".to_string())?;
        let parent = match head {
            Some(oid) => Some(
                repository
                    .find_commit(oid)
                    .map_err(|_| "Git 提交快照无效。".to_string())?,
            ),
            None => None,
        };
        let base_tree = match &parent {
            Some(commit) => Some(
                commit
                    .tree()
                    .map_err(|_| "Git 提交快照无效。".to_string())?,
            ),
            None => None,
        };
        let tree_oid = write_tree(&repository, base_tree.as_ref(), prefix, files)?;
        let tree = repository
            .find_tree(tree_oid)
            .map_err(|_| "无法生成 Git 提交树。".to_string())?;
        let signature =
            Signature::now(COMMIT_NAME, COMMIT_EMAIL).map_err(|_| "无法生成 Git 提交身份。")?;
        let parents: Vec<_> = parent.iter().collect();
        let commit = repository
            .commit(
                None,
                &signature,
                &signature,
                COMMIT_MESSAGE,
                &tree,
                &parents,
            )
            .map_err(|_| "无法生成 Git 同步提交。".to_string())?;
        repository
            .reference("refs/beidanci/local", commit, true, "拾词同步学习进度")
            .map_err(|_| "无法保存 Git 临时提交。".to_string())?;

        let mut remote = repository
            .remote_anonymous(url)
            .map_err(|_| "Git 克隆地址格式无效。".to_string())?;
        let refspec = format!("refs/beidanci/local:{branch}");
        match push_with_lease(&mut remote, &refspec, branch, head, commit, auth, deadline) {
            PushOutcome::Accepted => Ok(()),
            PushOutcome::Conflict => Err("conflict".into()),
            PushOutcome::Rejected => {
                // 服务端拒绝也可能是受保护分支。仅当分支实际改变时才让上层自动重试。
                let current = remote
                    .connect_auth(
                        Direction::Fetch,
                        Some(callbacks(auth, deadline)),
                        Some(proxy()),
                    )
                    .ok()
                    .and_then(|mut connection| advertised_tip(connection.remote(), branch).ok());
                if current.is_some_and(|tip| tip != head) {
                    return Err("conflict".into());
                }
                Err("Git 推送被拒绝，请检查仓库写权限和分支保护规则。".into())
            }
            PushOutcome::Failed(error) if error.code() == ErrorCode::NotFastForward => {
                Err("conflict".into())
            }
            PushOutcome::Failed(error) => Err(transfer_error(
                &error,
                "Git 推送失败，请检查仓库写权限和分支保护规则。",
            )),
        }
    }
}

/// 单次推送的明确结果，避免服务端拒绝与网络错误混在一起。
enum PushOutcome {
    /// 远端确认目标分支已经指向本轮提交。
    Accepted,
    /// 分支顶端与本轮固定快照不一致。
    Conflict,
    /// 服务端拒绝本次更新，需核对远端版本。
    Rejected,
    /// 其他无法确认写入结果的错误。
    Failed(git2::Error),
}

/// 只向目标分支发起普通快进推送，并在发送前核对服务端公告的旧值。
fn push_with_lease(
    remote: &mut git2::Remote<'_>,
    refspec: &str,
    branch: &str,
    head: Option<Oid>,
    commit: Oid,
    auth: &Auth,
    deadline: Instant,
) -> PushOutcome {
    let mut rejected = false;
    let mut accepted = false;
    let mut mismatched = false;
    let result = {
        let mut push_callbacks = callbacks(auth, deadline);
        push_callbacks.push_negotiation(|updates| {
            if matches_ref_updates(updates, branch, head, commit) {
                Ok(())
            } else {
                mismatched = true;
                Err(git2::Error::from_str("Git 分支已变化，请重新同步。"))
            }
        });
        push_callbacks.push_update_reference(|reference, status| {
            if reference == branch {
                if status.is_some() {
                    rejected = true;
                } else {
                    accepted = true;
                }
            }
            Ok(())
        });
        let mut options = PushOptions::new();
        options
            .remote_callbacks(push_callbacks)
            .proxy_options(proxy())
            .packbuilder_parallelism(1)
            .follow_redirects(RemoteRedirect::None);
        remote.push(&[refspec], Some(&mut options))
    };
    match result {
        _ if mismatched => PushOutcome::Conflict,
        _ if rejected => PushOutcome::Rejected,
        Ok(()) if accepted => PushOutcome::Accepted,
        Ok(()) => PushOutcome::Failed(git2::Error::from_str("Git 推送未得到远端确认。")),
        Err(error) => PushOutcome::Failed(error),
    }
}

impl Drop for GitRemote {
    /// 仅清理本轮在应用缓存中创建的临时裸仓库。
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.directory);
    }
}

/// 按入口地址协议解析密钥 JSON，拒绝空字段、URL 内嵌凭据和未知字段。
fn parse_auth(url: &str, secret: &str) -> Result<Auth, String> {
    if url.starts_with("https://") {
        let parsed: HttpsSecret =
            serde_json::from_str(secret).map_err(|_| "Git HTTPS 凭据格式无效。")?;
        validate_https_fields(&parsed)?;
        Ok(Auth::Https(parsed))
    } else {
        let parsed: SshSecret =
            serde_json::from_str(secret).map_err(|_| "Git SSH 凭据格式无效。")?;
        validate_ssh_fields(&parsed)?;
        let username = ssh_username(url)?;
        Ok(Auth::Ssh(SshAuth {
            username,
            private_key: parsed.private_key,
            passphrase: parsed.passphrase.filter(|value| !value.is_empty()),
            fingerprint: parse_fingerprint(&parsed.fingerprint)?,
        }))
    }
}

/// HTTPS 凭据只接受账号和令牌。
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct HttpsSecret {
    /// HTTPS 用户名。
    username: String,
    /// HTTPS 密码或访问令牌。
    token: String,
}

/// SSH 凭据只接受内存私钥、可选口令和明确的主机指纹。
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct SshSecret {
    /// PEM 或 OpenSSH 格式私钥正文。
    #[serde(rename = "privateKey")]
    private_key: String,
    /// 可选私钥口令，空串按无口令处理。
    passphrase: Option<String>,
    /// 形如 SHA256:... 的服务器公钥摘要。
    fingerprint: String,
}

/// 校验 HTTPS 凭据不含会截断 C 字符串或破坏请求的字符。
fn validate_https_fields(secret: &HttpsSecret) -> Result<(), String> {
    let invalid = |value: &str| {
        value.is_empty()
            || value.len() > 16 * 1024
            || value.contains('\0')
            || value.chars().any(|character| character.is_control())
    };
    if invalid(&secret.username) || invalid(&secret.token) {
        return Err("Git HTTPS 凭据格式无效。".into());
    }
    if secret.username.contains(':') {
        return Err("Git HTTPS 用户名格式无效。".into());
    }
    Ok(())
}

/// 校验 SSH 私钥长度、非空正文和可选口令，拒绝 NUL 字符。
fn validate_ssh_fields(secret: &SshSecret) -> Result<(), String> {
    if secret.private_key.len() > 128 * 1024
        || !secret.private_key.contains("PRIVATE KEY")
        || secret.private_key.contains('\0')
        || secret
            .passphrase
            .as_ref()
            .is_some_and(|value| value.len() > 16 * 1024 || value.contains('\0'))
    {
        return Err("Git SSH 私钥格式无效。".into());
    }
    Ok(())
}

/// 从已校验的 SSH URL 中读取登录用户名，不允许空用户名。
fn ssh_username(url: &str) -> Result<String, String> {
    let parsed = super::settings::parse_git_endpoint(url)?;
    if parsed.username().is_empty() {
        return Err("请在 SSH 克隆地址中指定用户名。".into());
    }
    Ok(parsed.username().to_owned())
}

/// 解码标准 SHA256 指纹，只接受规范 base64 和 32 字节结果。
fn parse_fingerprint(value: &str) -> Result<[u8; 32], String> {
    let encoded = value
        .strip_prefix("SHA256:")
        .ok_or("Git SSH 主机指纹必须使用 SHA256:... 格式。")?;
    if encoded.is_empty() || encoded.len() > 64 || encoded.contains('=') {
        return Err("Git SSH 主机指纹格式无效。".into());
    }
    let bytes = base64::Engine::decode(&base64::engine::general_purpose::STANDARD_NO_PAD, encoded)
        .map_err(|_| "Git SSH 主机指纹格式无效。".to_string())?;
    let fingerprint: [u8; 32] = bytes
        .try_into()
        .map_err(|_| "Git SSH 主机指纹格式无效。".to_string())?;
    let canonical = base64::Engine::encode(
        &base64::engine::general_purpose::STANDARD_NO_PAD,
        fingerprint,
    );
    if canonical != encoded {
        return Err("Git SSH 主机指纹格式无效。".into());
    }
    Ok(fingerprint)
}

/// 同步键必须保持扁平 ASCII 文件名，防止写出同步目录或覆盖树结构。
fn validate_key(key: &str) -> Result<(), String> {
    if key.is_empty()
        || key.len() > 128
        || key == "."
        || key == ".."
        || !key
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
    {
        return Err("Git 同步文件名格式无效。".into());
    }
    Ok(())
}

/// 在原提交树上按完整相对路径写入，保留仓库其他目录、同级文件和旧数据块。
fn write_tree(
    repository: &Repository,
    base: Option<&Tree<'_>>,
    prefix: &str,
    files: Vec<(String, Vec<u8>)>,
) -> Result<Oid, String> {
    let empty;
    let root = if let Some(tree) = base {
        tree
    } else {
        empty = repository
            .treebuilder(None)
            .and_then(|builder| builder.write())
            .and_then(|id| repository.find_tree(id))
            .map_err(|_| "无法初始化 Git 文件树。")?;
        &empty
    };
    let mut path = PathBuf::new();
    for segment in prefix.split('/') {
        path.push(segment);
        match root.get_path(&path) {
            Ok(entry) if entry.filemode_raw() == 0o040000 => (),
            Err(error) if error.code() == ErrorCode::NotFound => break,
            _ => return Err("Git 同步目录与仓库中的文件或子模块冲突。".into()),
        }
    }
    let mut updates = git2::build::TreeUpdateBuilder::new();
    for (key, bytes) in files {
        let oid = repository
            .blob(&bytes)
            .map_err(|_| "无法写入 Git 同步文件。")?;
        updates
            .upsert(format!("{prefix}/{key}"), oid, FileMode::Blob)
            .map_err(|_| "Git 同步文件路径无效。")?;
    }
    updates
        .create_updated(repository, root)
        .map_err(|_| "无法写入 Git 文件树。".into())
}

/// 核对 libgit2 实际准备发送的引用更新，必须只改目标分支且旧值等于固定顶端。
fn matches_ref_updates(
    updates: &[PushUpdate<'_>],
    branch: &str,
    head: Option<Oid>,
    commit: Oid,
) -> bool {
    updates.len() == 1
        && updates[0].dst_refname().ok() == Some(branch)
        && updates[0].dst() == commit
        && match head {
            Some(head) => updates[0].src() == head,
            None => updates[0].src().is_zero(),
        }
}
