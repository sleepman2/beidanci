# 本地开发指南

拾词的 Windows、Linux 和 Android 客户端共用 Vue 3、TypeScript、Pinia、Vite、Tauri 2、Rust 和 SQLite。学习、复习和设置均在本机完成，发音服务可在应用内配置。移动端工具链、构建和平台接入位置见 [Android 开发与验证](android.md)。

本文说明 Windows 下的环境安装、启动方式、验证命令和常见问题。项目运行环境要求以 [Tauri 环境准备文档](https://v2.tauri.app/start/prerequisites/) 为准。

## 环境安装

### 必需环境

- Windows 10/11 x64
- Node.js 22.12 或更新的受支持版本，包含 npm
- Rust MSVC 工具链，目标为 `x86_64-pc-windows-msvc`
- Visual Studio Build Tools，安装“使用 C++ 的桌面开发”工作负载，包含 MSVC 编译器和 Windows SDK
- WebView2 Runtime（Windows 11 通常已内置）
- Git（获取源码和查看提交记录时使用）

建议通过 [rustup](https://rustup.rs/) 安装 Rust，并确保 `rustc` 和 `cargo` 来自同一套完整工具链：

```powershell
rustup default stable-x86_64-pc-windows-msvc
rustc -vV
cargo --version
```

`rustc -vV` 中的 `host` 应为 `x86_64-pc-windows-msvc`。如果使用 vfox、scoop 等版本管理器，请确认所选 Rust 安装包含该目标的标准库；只安装 `rustc` 组件不足以编译项目。

Build Tools 可以从 [Visual Studio 下载页面](https://visualstudio.microsoft.com/downloads/) 获取。安装时勾选“使用 C++ 的桌面开发”，并确认包含：

- MSVC 生成工具（如 v143）
- Windows 10/11 SDK

也可以使用 winget（安装需要管理员权限，耗时取决于网络和磁盘速度）：

```powershell
winget install --id Microsoft.VisualStudio.2022.BuildTools --override "--wait --passive --add Microsoft.VisualStudio.Workload.VCTools --includeRecommended"
```

安装完成后重新打开 PowerShell。Cargo 会自动定位 MSVC 工具链，通常不需要把 `link.exe` 加入 PATH。

### 获取源码并安装依赖

在项目根目录执行：

```powershell
npm ci
```

使用 `npm ci` 而不是随意执行 `npm install`，以保持依赖与 `package-lock.json` 一致。项目没有需要预先配置的环境变量模板。

### 验证环境

先验证 Rust 能调用 MSVC 链接器：

```powershell
cargo check --manifest-path src-tauri/Cargo.toml --locked
```

首次运行需要下载并编译 Rust 依赖，耗时可能较长。再运行测试：

```powershell
npm test
cargo test --manifest-path src-tauri/Cargo.toml --locked
```

如果 `cargo check` 通过、但应用启动异常，继续查看下面的“常见问题”。

## 启动说明

### 启动完整桌面应用

在项目根目录执行：

```powershell
npm run tauri dev
```

Tauri 会自动执行 `npm run dev`，启动 Vite 开发服务器 `http://localhost:1420`，编译 Rust 程序并打开桌面窗口。首次编译或 Rust 依赖更新后需要等待一段时间。

启动前建议先从系统托盘完全退出已安装的拾词版本。开发版与安装版使用同一个应用标识和本机数据目录，单实例插件可能会让新进程只唤醒已有实例。

### 仅启动前端

```powershell
npm run dev
```

然后访问 `http://localhost:1420`。这种方式适合查看页面布局和调试纯前端逻辑，但没有 Tauri IPC，任务读写、SQLite、发音、托盘和窗口控制等功能不可用。需要验证完整功能时使用 `npm run tauri dev`。

### 数据与可选功能

开发模式启动后，数据库位于：

```text
%LOCALAPPDATA%\app.beidanci.desktop\vocabulary.db
```

数据库会在首次启动时自动创建。调试会直接读写本机实际学习数据，如需保留现有进度，请先退出应用并备份该文件。

发音是可选功能。在「发音设置」选择本地或在线引擎。离线调试先[准备语音组件](#构建离线语音组件)。高级在线调试需要兼容 `/v1/audio/speech` 的服务地址、音色和鉴权信息。

开发完整版词库时，将 [kajweb/dict 对应快照](https://github.com/kajweb/dict/archive/3992bcb94c800a2fd38a9fd6ff95b2353e755363.zip) 保存为 `reference/dict-master.zip`。开发模式检测到该压缩包时会启用内置词库；精简版和普通前端测试不需要它。

### 调试与测试

- 前端单元测试：`npm test`
- Rust 测试：`cargo test --manifest-path src-tauri/Cargo.toml --locked`
- 前端生产构建与类型检查：`npm run build`
- 完整桌面调试：`npm run tauri dev`
- Rust 断点调试：`src-tauri/Cargo.toml` 的 `[profile.dev]` 当前配置为 `debug = 0`，默认不生成完整调试符号。可临时设置 `CARGO_PROFILE_DEV_DEBUG=2` 后重新运行 `npm run tauri dev`，调试结束后关闭该环境变量即可。

## 常见启动问题

### `can't find crate for std` 或 `core`

典型报错：

```text
error[E0463]: can't find crate for `std`
note: the `x86_64-pc-windows-msvc` target may not be installed
```

这表示 `rustc` 找不到当前主机目标的 Rust 标准库，不是项目依赖问题。先检查：

```powershell
rustc --print sysroot
Get-ChildItem (rustc --print sysroot) -Recurse -Filter 'libstd-*.rlib' -ErrorAction SilentlyContinue
```

推荐使用 rustup 安装完整工具链：

```powershell
rustup target add x86_64-pc-windows-msvc
```

如果使用 vfox 等版本管理器，而 `rustup` 命令不存在，不要只执行 `rustup target add`。需要确认版本管理器安装的是完整 MSVC 工具链，或改用 rustup 管理 Rust，并让当前终端中的 `rustc`、`cargo` 指向完整工具链。某些 vfox Rust 版本会把 `rust-std` 组件放在单独目录，Windows 上未合并进 `rustc` 的 sysroot，也会出现相同错误；重新安装为 rustup 工具链通常最稳妥。

### `linker link.exe not found`

典型报错：

```text
error: linker `link.exe` not found
```

这表示 Rust 标准库已经可用，但缺少 MSVC 链接环境。安装 Visual Studio Build Tools 的“使用 C++ 的桌面开发”工作负载，并确认包含 MSVC 生成工具和 Windows SDK。安装后重新打开 PowerShell，再运行 `cargo check`。

如果仍然失败，可先打开“Developer PowerShell for VS”验证：

```powershell
cargo check --manifest-path src-tauri/Cargo.toml --locked
```

验证成功后回到普通 PowerShell 启动即可；通常不需要手动把 `link.exe` 加到 PATH。

### `Port 1420 is already in use`

`npm run dev` 使用 `--strictPort` 固定 1420 端口。上一次未退出的 Vite 进程或桌面进程可能仍占用端口。先从系统托盘退出拾词，再检查端口：

```powershell
Get-NetTCPConnection -LocalPort 1420 -State Listen
```

根据返回的 `OwningProcess` 结束占用该端口的开发进程；如果不确定进程用途，先确认命令行，不要直接结束无关的 Node 程序：

```powershell
Get-CimInstance Win32_Process -Filter "ProcessId=<OwningProcess>"
Stop-Process -Id <OwningProcess> -Force
```

### 启动后窗口没有出现，或第二次启动没有新窗口

项目启用了单实例插件，且窗口关闭按钮默认是收起到托盘，而不是退出进程。先从系统托盘选择“退出拾词”，确认没有旧的 `beidanci.exe` 后，再执行 `npm run tauri dev`。

### `os error 183`（文件已存在）或访问应用数据目录失败

如果在受限沙箱、远程会话或权限受限的终端中启动，程序可能在初始化 `%LOCALAPPDATA%\app.beidanci.desktop` 时失败。请改用正常权限的普通 PowerShell 启动，并确认当前 Windows 用户可以访问该目录。不要把沙箱内的权限错误误判为数据库损坏；也不要在未备份时删除整个数据目录。

### WebView 窗口空白或无法加载页面

确认 WebView2 Runtime 已安装，并确认 `npm run tauri dev` 的日志中 Vite 已成功监听 `http://localhost:1420`。如果只是执行了 `npm run dev`，浏览器访问页面属于纯前端模式，不具备桌面能力；请使用 Tauri 模式验证完整功能。

### 完整版内置词库不出现

检查 `reference/dict-master.zip` 是否存在且路径正确。精简版不会加载该压缩包；开发模式只有检测到压缩包时才启用内置词库。普通导入 JSON/JSONL 词本不依赖这个文件。

### 首次 Rust 编译很慢或下载依赖失败

`cargo check` 和 `cargo test` 首次运行需要下载并编译 Tauri 及 SQLite 等依赖。确认网络可访问 crates.io 和 Rust 组件下载源，保持终端网络稳定后重试。已有编译缓存位于 `src-tauri/target/`，不要为了排查普通启动问题随意删除它。

## 构建发布包

Windows x64 和 Linux x64 共用以下构建命令。Linux Mint 22 或 Ubuntu 24.04 构建机需要 Node.js 22、Rust、Git 和以下系统依赖。

```sh
sudo apt install build-essential pkg-config libwebkit2gtk-4.1-dev libgtk-3-dev libayatana-appindicator3-dev librsvg2-dev libssl-dev libdbus-1-dev
npm ci
```

要验证 Linux 凭据存取，安装 `dbus` 和 `gnome-keyring` 后，在项目根目录运行 `bash scripts/test-linux-credentials.sh`。脚本在独立的 D-Bus 会话中创建临时密钥环。

构建完整版前，请先准备上文的 `reference/dict-master.zip`。在项目根目录运行测试和打包命令。

```powershell
npm test
cargo test --manifest-path src-tauri/Cargo.toml --locked
npm run release
```

也可以单独运行：

```powershell
npm run release:full
npm run release:lite
```

产物位于 `release/<版本号>/`。Windows 生成安装程序和独立运行压缩包，Linux 生成 `beidanci-full-x64.deb` 和 `beidanci-lite-x64.deb`。发布脚本以 Python 3 准备内置离线语音。Windows 构建机需安装包含 x64 可再发行 DLL 的 MSVC 工具，NSIS 和便携 ZIP 都随包提供语音运行库所需的 Visual C++ DLL。可通过 `VCToolsRedistDir` 指定 MSVC 可再发行目录。用 `BEIDANCI_RELEASE_DIR` 可将候选产物归档到独立目录。直接调用 Tauri CLI 适合构建和调试界面，正式交付使用上述发布入口。

### 构建离线语音组件

桌面和 Android 发布脚本调用 [speech-pack.py](../scripts/speech-pack.py)，从 `release/.speech-cache` 准备并校验模型、声线、词典、推理库和许可。首次缺少缓存时会下载固定版本的输入。缓存齐全后设置 `BEIDANCI_SPEECH_OFFLINE=1` 可禁止下载语音资源。可信摘要与程序共用 [pico.json](../src-tauri/src/speech/local/pico.json)，随包的 `manifest.json` 记录语音资源的来源、许可证和变换。桌面端从应用资源目录下的 `bundled-speech/pico-v1` 读取，Android 从 APK 读取。

~~~powershell
python scripts/speech-pack.py windows
python scripts/speech-pack.py windows --offline --makensis 'C:\工具\NSIS\makensis.exe'
python scripts/speech-pack.py linux
python scripts/speech-pack.py android
npm run android:build
~~~

单独调用 `speech-pack.py` 用于维护旧版组件和复验历史候选，会替换该平台的组件目录。Windows 的第二条使用本机 NSIS 编译器绝对路径生成组件安装程序。Linux 主机用 `python3`。`npm run android:build` 生成本地验证用的通用 APK。向 GitHub Release 上传时，按 [Android 发布规则](android.md#github-release-发布规则)提供 ARM64 和 ARMv7 两个独立 APK。

桌面组件位于 `release/<版本号>/speech-windows` 或 `speech-linux`。将 ZIP 里的 `speech/pico-v1` 放到程序或应用本地数据目录下，便携目录优先。Windows 需 WebView2 与 x64 Visual C++ 运行库。安装程序支持安装、回退和停用。升级中断后，程序仅在活动目录缺失时读取暂存区的旧包，重新运行维护程序可完成恢复。Linux 的手动切换步骤见 ZIP 中的 `INSTALL.txt`。退出应用后操作组件。

内置资源可用时，全新的学习数据库初始化为离线模式。升级的数据库沿用已保存模式及在线端点和凭据引用。版本号保存在当前连接的临时表中。本地 WAV 只驻留内存。恢复旧程序前注意它仍按保留的在线地址派发，详见[降级说明](tts/README.md#回退有问题的版本)。[验收记录](tts/acceptance.md)列出测试覆盖和缺口。
