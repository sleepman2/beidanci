# Android 开发与验证

拾词的 Android 调试版与 Windows x64 共用学习数据模型、答题规则和同步格式。最低 Android API 24，当前目标 API 37。Android 完整版内置 81 本离线词书。

## GitHub Release 发布规则

后续每次发布只上传两个 Android APK。每个 APK 对应一种架构，用户按设备支持的 ABI 选择其一。

| 架构 | Android ABI | 发布文件 |
| --- | --- | --- |
| ARM64 | `arm64-v8a` | `beidanci-full-android-arm64-v8a-debug.apk` |
| ARMv7 | `armeabi-v7a` | `beidanci-full-android-armeabi-v7a-debug.apk` |

两个包都内置完整词书和离线语音，并沿用应用 ID `app.beidanci.android` 和现有签名。可以用 `adb shell getprop ro.product.cpu.abilist` 查看设备支持的 ABI。列表包含 `arm64-v8a` 时选 ARM64 包，仅支持 32 位 ARM 时选 ARMv7 包。

发版前分别检查两个 APK 的原生库目录，每个包只应包含表中对应 ABI 的应用库和 ONNX Runtime。验证该架构上的安装、覆盖升级和飞行模式试听，将两个文件的 SHA-256 写入发布校验清单。现有 `npm run android:build` 仍生成通用调试包，用于本地验证，包括 x86_64 模拟器。发版时需要另行构建并校验两个单架构包。

## 构建与安装

在仓库根目录运行以下 PowerShell 命令。先按 [本地开发指南](development.md) 准备桌面开发环境，将完整词库放在 `reference/dict-master.zip`。

```powershell
npm ci
npm run android:build
$adb = 'D:\Develop\tools\Android\Sdk\platform-tools\adb.exe'
& $adb devices -l
& $adb -s '<设备序列号>' install -r release/0.2.10/beidanci-full-android-debug.apk
```

将 `<设备序列号>` 换成第一列的设备标识。安装后可断开 USB，从桌面打开拾词。`npm run android:dev` 用于连接开发服务器。调试包用本机调试证书签名，覆盖安装需要相同的签名。版本目录由 `src-tauri/tauri.conf.json` 的版本号决定。

本地构建的通用 APK 含 ARM64、ARMv7 和 x86_64，默认内置语音。构建脚本将公共资源写入 `assets/speech/pico-v1/`，各 ABI 的运行库放入各自的 `lib/<ABI>/`。通用 APK 压缩原生库，安装时由系统解压匹配设备的架构。运行时通过 Android 资源管理器读取模型。构建机首次准备资源需要联网，缓存齐备后可以设置 `BEIDANCI_SPEECH_OFFLINE=1` 禁止下载。开发时可运行 `npm run android:dev -- --speech` 启用相同资源。

全新安装后切到飞行模式，进入「我的设置 → 发音设置」，确认本地语音可用并试听单词和例句。重启后验证点播、自动连播、切后台和恢复。用同一签名覆盖升级，并复测已保存的在线配置和发音模式。

默认 SDK 目录为 `D:\Develop\tools\Android\Sdk`。`scripts/android.mjs` 在子进程中选择以下工具，其他机器可以设置 `ANDROID_HOME`、`NDK_HOME`、`RUSTUP_HOME`、`GRADLE_USER_HOME` 和 `BEIDANCI_OPENSSL_ROOT`。

- Android SDK Platform 36 和 37.0、Build Tools 35/36/37、Platform Tools、NDK 28.2.13676358、CMake 3.22.1。本轮使用 JDK 17，Gradle Wrapper 9.9.2。构建缓存位于 `D:\Develop\tools\Android\Gradle`。
- 本机用 `D:\Develop\tools\Android\Rust` 下的独立 Rust MSVC 工具链。使用已有 rustup 时，运行 `rustup target add aarch64-linux-android armv7-linux-androideabi x86_64-linux-android`。
- Android Git 使用 libgit2 和 libssh2，需要支持读取 CA 文件的 OpenSSL。每个目标在 `D:\Develop\tools\Android\openssl\4.1.0-android\<Rust 目标>` 下提供 `libcrypto.a`、`libssl.a`、`include/openssl`。构建脚本用目标专属环境变量传入这些库。换机时请先准备同样的目录结构。默认 vendored OpenSSL 在 Android 会加 `no-stdio`，这会影响 Git 的 CA 文件加载。

### 在其他 Windows 构建机准备 OpenSSL

执行 `cargo fetch --locked --manifest-path src-tauri/Cargo.toml`，从 Cargo 缓存的 `openssl-src-400.1.0+4.1.0/openssl` 为每个目标分别复制一份源文件到上述目标目录。在 MSYS2 的 MSYS 终端中安装 Perl 和 GNU Make，将 NDK 的 `toolchains/llvm/prebuilt/windows-x86_64/bin` 放在 PATH 前面。每个目录单独运行以下命令，按表替换前两个变量。

| Rust 目标 | OpenSSL 平台 | Clang 目标 |
| --- | --- | --- |
| aarch64-linux-android | linux-aarch64 | aarch64-linux-android24 |
| armv7-linux-androideabi | linux-armv4 | armv7a-linux-androideabi24 |
| x86_64-linux-android | linux-x86_64 | x86_64-linux-android24 |

```bash
ssl_platform=linux-aarch64
clang_target=aarch64-linux-android24
export CC=clang AR=llvm-ar RANLIB=llvm-ranlib
perl ./Configure "$ssl_platform" --prefix=/usr/local --openssldir=/etc/ssl no-shared no-module no-tests no-comp no-zlib no-zlib-dynamic --libdir=lib -O2 -DANDROID -ffunction-sections -fdata-sections -fPIC "--target=$clang_target"
make -j6 build_libs
```

## 使用与数据

- 「选择文件」使用系统文档选择器。Android 的 MIME 过滤会让部分 JSONL 文件变灰，因此允许浏览所有文件。选择后使用原来的 `File.text()` 和 `parseBook` 校验内容。只授予所选文件的读取权限。
- 学习时，点「继续」提交本次选择。回到前台继续当前题，强制停止后从首页点「继续学习」恢复已提交进度。关闭弹窗、退出学习、返回首页和从首页退到后台均可使用系统返回操作。
- 本地离线发音使用随包的英文模型和内存缓存。高级在线发音使用设置中的语音服务与本机 MP3 缓存，首次合成需要能访问该服务。
- WebDAV 和 S3 使用原有的 ETag、条件写入和冲突检查。自动同步可以选择启动、进入后台和返回前台。系统强制停止进程时以本地已提交的数据为准。
- Git HTTPS 输入账号和令牌。SSH 使用带用户名的克隆地址、私钥、可选口令，以及从服务器管理员或服务商核实的 `SHA256:…` 主机指纹。支持 `ssh://git@host/path` 和 `git@host:path`。私钥用于进程内认证。AndroidKeyStore 保护加密密钥，凭据密文写入应用私有的 `noBackupFilesDir`。Windows Git 继续使用系统 Git。

## 平台接入位置

| 边界 | 当前实现和后续接入点 |
| --- | --- |
| 页面和学习 | `src/App.vue`、`src/tasks`、`src/importer`、`src/engine`、`src/store.ts` 共用。`src/platform` 负责目标识别、前后台监听和可视区域。 |
| 启动和数据 | `src-tauri/src/main.rs` 调用 `lib.rs::run`。移动入口由 Tauri 导出。SQLite 仍使用 `app_local_data_dir()/vocabulary.db` 和 `storage::init`。同步及答题 IPC 保持原参数和返回值。 |
| Windows | `tauri.conf.json` 保留 `app.beidanci.desktop` 和 `%LOCALAPPDATA%\app.beidanci.desktop`。`platform/desktop.rs` 管理托盘、窗口、快捷键与单实例。`npm run release` 构建完整版和精简版。 |
| Android | `tauri.android.conf.json`、`capabilities/android.json`、`gen/android` 负责包名 `app.beidanci.android`、权限、Gradle 和原生入口。`MainActivity.kt` 处理导航栏、键盘与返回操作。`CredentialPlugin.kt` 连接 `platform/credentials`。`sync/git_mobile.rs` 负责 Git。 |
| Linux | `tauri.linux.conf.json` 配置 Debian 安装包。`platform/desktop.rs` 管理窗口、托盘、快捷键与单实例，`platform/credentials/linux.rs` 访问 Secret Service。 |
| macOS | 接入时添加对应 Tauri 配置，接入 Keychain，并验证桌面权限、窗口、托盘、快捷键、签名、打包和系统 Git。 |
| iOS | 在 macOS 上生成 iOS 工程，补 `tauri.ios.conf.json`、移动权限、签名与文件选择测试。复用移动入口，接入 Keychain 和 iOS 可用的 Git 传输，调整相应的 Cargo 条件与表单。 |
| HarmonyOS NEXT | 接入时创建 ArkTS/ArkUI 工程和权限配置，用原生桥接调用提取出的 Rust 学习与存储逻辑。按现有 IPC 语义映射页面请求，单独适配文件、生命周期、沙箱目录、凭据与联网能力。 |

macOS、iOS 和 HarmonyOS NEXT 的实际工程和设备验收在各平台接入时完成。
