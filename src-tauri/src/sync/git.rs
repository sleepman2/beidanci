use std::{
    path::PathBuf,
    process::{Output, Stdio},
    time::Duration,
};

use tokio::{io::AsyncWriteExt, process::Command, time::timeout};
use uuid::Uuid;

/// 每次网络操作都有上限，系统凭据助手和 SSH 均使用非交互模式。
const TIMEOUT: Duration = Duration::from_secs(45);
/// Git 与其他驱动使用同样的单文件大小限制。
const MAX_FILE_BYTES: usize = 700 * 1024;

/// 本轮独占裸仓库和读到的分支版本，不使用用户的工作树或索引。
pub(super) struct GitRemote {
    /// 唯一的临时裸仓库，结束后清理。
    directory: PathBuf,
    /// 不含凭据的克隆地址。
    url: String,
    /// 本轮读写的完整远端引用。
    branch: String,
    /// 仓库内的同步目录。
    prefix: String,
    /// 读取时的分支顶端，首次创建分支时没有父提交。
    head: Option<String>,
    /// file 传输仅供自动化测试。
    local: bool,
}

impl GitRemote {
    /// 读取分支浅快照，只使用系统 Git 支持的 HTTPS 或 SSH。
    pub(super) async fn open(url: &str, branch: &str, path: &str) -> Result<Self, String> {
        let endpoint = super::settings::git_endpoint(url)?;
        Self::open_repository(endpoint, branch, path, false).await
    }

    /// 真实 Git 测试使用裸仓库路径，生产设置入口只允许网络协议。
    #[cfg(test)]
    pub(super) async fn open_local(url: &str, branch: &str, path: &str) -> Result<Self, String> {
        Self::open_repository(url.to_owned(), branch, path, true).await
    }

    /// 区分空分支和网络错误，只抓取指定分支的最新提交。
    async fn open_repository(
        url: String,
        branch: &str,
        path: &str,
        local: bool,
    ) -> Result<Self, String> {
        let directory = std::env::temp_dir().join(format!("beidanci-git-{}", Uuid::new_v4()));
        tokio::fs::create_dir(&directory)
            .await
            .map_err(|_| "无法创建 Git 临时目录。")?;
        let mut remote = Self {
            directory,
            url,
            branch: format!("refs/heads/{branch}"),
            prefix: path.to_owned(),
            head: None,
            local,
        };
        let tip = remote.branch_tip().await?;
        let format = match tip.as_deref().map(str::len) {
            Some(64) => "--object-format=sha256",
            _ => "--object-format=sha1",
        };
        remote
            .git(
                &["init", "--bare", "--quiet", "--template=", format, "."],
                None,
            )
            .await?;
        if tip.is_some() {
            remote
                .git(
                    &[
                        "fetch",
                        "--quiet",
                        "--depth=1",
                        "--no-tags",
                        "--no-recurse-submodules",
                        "--",
                        &remote.url,
                        &remote.branch,
                    ],
                    None,
                )
                .await?;
            let oid = remote
                .git(&["rev-parse", "--verify", "FETCH_HEAD^{commit}"], None)
                .await?;
            remote.head = Some(parse_oid(&oid)?.to_owned());
        }
        Ok(remote)
    }

    /// exit 2 表示引用不存在，其他失败需要保留本地进度并让用户检查连接。
    async fn branch_tip(&self) -> Result<Option<String>, String> {
        let output = self
            .run(
                &[
                    "ls-remote",
                    "--exit-code",
                    "--refs",
                    "--",
                    &self.url,
                    &self.branch,
                ],
                None,
            )
            .await?;
        if output.status.code() == Some(2) {
            return Ok(None);
        }
        if !output.status.success() {
            return Err(git_error(
                &output.stderr,
                "无法读取 Git 仓库，请检查克隆地址和访问权限。",
            ));
        }
        let (oid, reference) = split_record(&output.stdout)?;
        if reference.strip_suffix(b"\n").unwrap_or(reference) != self.branch.as_bytes() {
            return Err("Git 返回了不匹配的分支。".into());
        }
        Ok(Some(parse_oid(oid)?.to_owned()))
    }

    /// 在同一提交快照中读取普通文件，拒绝符号链接、子模块和超大对象。
    pub(super) async fn get(&self, key: &str) -> Result<Option<(Vec<u8>, String)>, String> {
        let Some(head) = &self.head else {
            return Ok(None);
        };
        let (mode, oid) = match self.entry(head, &format!("{}/{key}", self.prefix)).await? {
            Some(entry) => entry,
            None => return Ok(None),
        };
        if mode != "100644" && mode != "100755" {
            return Err("Git 同步文件必须为普通文件。".into());
        }
        let size = self.git(&["cat-file", "-s", &oid], None).await?;
        let size = std::str::from_utf8(&size)
            .ok()
            .and_then(|s| s.trim().parse::<usize>().ok());
        if !size.is_some_and(|size| size < MAX_FILE_BYTES) {
            return Err("Git 同步文件过大或格式无效。".into());
        }
        let bytes = self.git(&["cat-file", "blob", &oid], None).await?;
        Ok(Some((bytes, oid)))
    }

    /// 读取指定路径的原始树条目，关闭路径模式解析。
    async fn entry(&self, head: &str, path: &str) -> Result<Option<(String, String)>, String> {
        let listing = self
            .git(
                &[
                    "--literal-pathspecs",
                    "ls-tree",
                    "-z",
                    "--full-tree",
                    head,
                    "--",
                    path,
                ],
                None,
            )
            .await?;
        if listing.is_empty() {
            return Ok(None);
        }
        let (metadata, name) = split_record(&listing)?;
        if name.strip_suffix(&[0]) != Some(path.as_bytes()) {
            return Err("Git 返回了不匹配的同步路径。".into());
        }
        let mut fields = std::str::from_utf8(metadata)
            .map_err(|_| "Git 文件树格式无效。")?
            .split_whitespace();
        let mode = fields.next().ok_or("Git 文件树缺少条目权限。")?.to_owned();
        let oid =
            parse_oid(fields.nth(1).ok_or("Git 文件树缺少对象标识。")?.as_bytes())?.to_owned();
        Ok(Some((mode, oid)))
    }

    /// 把数据块和清单做成一条快进提交。分支顶端任何变化都让上层重新比较。
    pub(super) async fn publish(&self, files: Vec<(String, Vec<u8>)>) -> Result<(), String> {
        if let Some(head) = &self.head {
            let mut prefix = String::new();
            for component in self.prefix.split('/') {
                if !prefix.is_empty() {
                    prefix.push('/');
                }
                prefix.push_str(component);
                if self
                    .entry(head, &prefix)
                    .await?
                    .is_some_and(|(mode, _)| mode != "040000")
                {
                    return Err("Git 同步目录与仓库中的文件或子模块冲突。".into());
                }
            }
            self.git(&["read-tree", head], None).await?;
        }
        let mut index = Vec::new();
        for (key, bytes) in files {
            if bytes.len() >= MAX_FILE_BYTES {
                return Err("Git 同步文件超过大小限制。".into());
            }
            let oid = self
                .git(&["hash-object", "-w", "--stdin"], Some(&bytes))
                .await?;
            index.extend_from_slice(
                format!("100644 {}\t{}/{}\0", parse_oid(&oid)?, self.prefix, key).as_bytes(),
            );
        }
        self.git(&["update-index", "-z", "--index-info"], Some(&index))
            .await?;
        let tree = self.git(&["write-tree"], None).await?;
        let mut args = vec![
            "-c",
            "user.name=拾词",
            "-c",
            "user.email=sync@beidanci.local",
            "commit-tree",
            "--no-gpg-sign",
            parse_oid(&tree)?,
            "-m",
            "拾词同步学习进度",
        ];
        if let Some(head) = &self.head {
            args.extend(["-p", head]);
        }
        let commit = self.git(&args, None).await?;
        let refspec = format!("{}:{}", parse_oid(&commit)?, self.branch);
        let lease = format!(
            "--force-with-lease={}:{}",
            self.branch,
            self.head.as_deref().unwrap_or("")
        );
        let output = self
            .run(
                &[
                    "push",
                    "--porcelain",
                    "--no-verify",
                    "--no-follow-tags",
                    "--recurse-submodules=no",
                    &lease,
                    "--",
                    &self.url,
                    &refspec,
                ],
                None,
            )
            .await?;
        if output.status.success() {
            return Ok(());
        }
        let status = String::from_utf8_lossy(&output.stdout);
        if status
            .lines()
            .any(|line| line.starts_with("!\t") && line.contains("[rejected]"))
            || (status.contains("[remote rejected] (failed to update ref)")
                && self.branch_tip().await.is_ok_and(|tip| tip != self.head))
        {
            return Err("conflict".into());
        }
        Err(git_error(
            &output.stderr,
            "Git 推送失败，请检查仓库写权限和分支保护规则。",
        ))
    }

    /// 执行局部 Git 操作，只向调用方返回脱敏后的错误。
    async fn git(&self, args: &[&str], input: Option<&[u8]>) -> Result<Vec<u8>, String> {
        let output = self.run(args, input).await?;
        if !output.status.success() {
            return Err(git_error(
                &output.stderr,
                "无法读写 Git 同步数据，请检查仓库和同步目录。",
            ));
        }
        Ok(output.stdout)
    }

    /// 参数直接交给系统 Git，隔离仓库环境，保留用户设置的凭据助手和 SSH 密钥。
    async fn run(&self, args: &[&str], input: Option<&[u8]>) -> Result<Output, String> {
        let mut command = Command::new("git");
        for (name, _) in std::env::vars_os() {
            let key = name.to_string_lossy().to_ascii_uppercase();
            if key.starts_with("GIT_") {
                command.env_remove(name);
            }
        }
        command
            .current_dir(&self.directory)
            .args([
                "--no-pager",
                "-c", "core.sshCommand=ssh -o BatchMode=yes -o StrictHostKeyChecking=yes -o ConnectTimeout=8 -o ServerAliveInterval=10 -o ServerAliveCountMax=2",
                "-c", "credential.interactive=false",
                "-c", "http.followRedirects=false",
                "-c", "maintenance.auto=false",
                "-c", "gc.auto=0",
            ])
            .args(args)
            .env("LC_ALL", "C")
            .env("GCM_INTERACTIVE", "Never")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_ALLOW_PROTOCOL", if self.local { "file" } else { "https:ssh" })
            .env("GIT_CEILING_DIRECTORIES", self.directory.parent().unwrap())
            .env("GIT_AUTHOR_NAME", "拾词")
            .env("GIT_AUTHOR_EMAIL", "sync@beidanci.local")
            .env("GIT_COMMITTER_NAME", "拾词")
            .env("GIT_COMMITTER_EMAIL", "sync@beidanci.local")
            .stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        #[cfg(windows)]
        {
            /// 禁止每个 Git 命令弹出控制台窗口。
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            command.creation_flags(CREATE_NO_WINDOW);
        }
        let mut child = command.spawn().map_err(|error| match error.kind() {
            std::io::ErrorKind::NotFound if cfg!(windows) => {
                "找不到系统 Git，请安装 Git for Windows 并重新打开拾词。"
            }
            std::io::ErrorKind::NotFound => {
                "找不到系统 Git，请安装 Git 并确保它在 PATH 中，然后重新打开拾词。"
            }
            _ => "无法启动系统 Git。",
        })?;
        timeout(TIMEOUT, async {
            if let (Some(bytes), Some(mut stdin)) = (input, child.stdin.take()) {
                stdin
                    .write_all(bytes)
                    .await
                    .map_err(|_| "无法写入 Git 进程。")?;
            }
            child
                .wait_with_output()
                .await
                .map_err(|_| "无法读取 Git 进程的结果。")
        })
        .await
        .map_err(|_| "Git 操作超时，请检查网络后重试。")?
        .map_err(str::to_owned)
    }
}

impl Drop for GitRemote {
    /// 仅清理本轮创建的临时仓库。
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.directory);
    }
}

/// Git 用制表符分隔对象元数据和分支名或文件名，保留其原始字节。
fn split_record(bytes: &[u8]) -> Result<(&[u8], &[u8]), String> {
    let tab = bytes
        .iter()
        .position(|byte| *byte == b'\t')
        .ok_or("Git 返回的数据格式无效。")?;
    Ok((&bytes[..tab], &bytes[tab + 1..]))
}

/// 对象标识来自 Git，使用前校验长度和字符，避免当作参数或路径解析。
fn parse_oid(bytes: &[u8]) -> Result<&str, String> {
    let oid = std::str::from_utf8(bytes)
        .map_err(|_| "Git 对象标识格式无效。")?
        .trim();
    if matches!(oid.len(), 40 | 64) && oid.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        Ok(oid)
    } else {
        Err("Git 对象标识格式无效。".into())
    }
}

/// 使用固定提示，避免回显 Git 远端地址、命令输出或用户的凭据。
fn git_error(stderr: &[u8], fallback: &str) -> String {
    let message = String::from_utf8_lossy(stderr).to_ascii_lowercase();
    if message.contains("host key verification failed") {
        "SSH 主机密钥尚未受信任，请先用系统 Git 连接并核对主机密钥。".into()
    } else if message.contains("authentication failed")
        || message.contains("terminal prompts disabled")
        || message.contains("permission denied (publickey")
    {
        "Git 认证失败，请检查系统 Git 的凭据助手或 SSH 密钥。".into()
    } else {
        fallback.into()
    }
}
