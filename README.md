# 拾词

拾词是一个面向 Windows 的本地英语词汇学习应用。导入自己的词本后，可以按组学习新词、复习到期单词，并在退出后继续上一次的练习。

## 下载

Windows x64 安装包和独立运行版将在 [GitHub Releases](https://github.com/sleepman2/beidanci/releases) 提供。

- 安装版运行 `*-x64-setup.exe` 后，从开始菜单打开拾词。
- 独立运行版直接打开 `beidanci.exe`。

## 使用

1. 点击「新建任务」，选择 JSON 或 JSONL 词本文件。
2. 选择每组 10、15 或 20 个词，按词本顺序学习或随机抽取，也可以启用拼写测试。
3. 完成选择释义、看词想义和看义想词等练习。拾词用 FSRS 安排复习时间，首页显示当前任务的到期复习和最近一周的学习统计。
4. 学习时可将单词加入熟词本。熟词在所有任务中共用，可以在熟词本里搜索或取消标记。

应用支持日间和夜间主题、学习浮窗及系统托盘。按 `Ctrl+Alt+B` 可显示或隐藏主窗口，前提是该快捷键未被其他程序占用。

### 词本格式

JSON 文件使用对象数组，JSONL 文件每行写一个对象。`word` 和 `meaning` 为必填的非空字符串。可选字段包括 `phonetic`、`uk`、`sentences`、`phrases`、`mnemonic` 和 `definition`。例句和短语使用含 `en`、`zh` 字段的对象数组。

```json
[
  {
    "word": "harbor",
    "meaning": "港湾",
    "sentences": [
      { "en": "We watched the fog lift over the harbor.", "zh": "我们看着港湾上空的雾渐渐散去。" }
    ]
  },
  { "word": "lantern", "meaning": "灯笼" }
]
```

### 数据和发音

词本、学习记录和设置保存在本机 SQLite 数据库 `%LOCALAPPDATA%\app.beidanci.desktop\vocabulary.db` 中。学词和复习可以离线进行。

发音为可选功能。在语音设置中填入兼容 `/v1/audio/speech` 的 Edge TTS 服务地址，选择音色和语速。若服务要求 Bearer 密钥，可在设置中输入并保存到 Windows 凭据管理器。合成发音时，所选英文单词或例句会发送至配置的服务。

## 本地开发

前端使用 Vue 3、TypeScript、Pinia 和 Vite，桌面端使用 Tauri 2、Rust 和 SQLite。

在 Windows 上准备 Node.js 22.12 或更新的受支持版本、Rust MSVC 工具链、Microsoft C++ Build Tools 和 WebView2 Runtime。详细步骤见 [Tauri 环境准备文档](https://v2.tauri.app/start/prerequisites/)。

```powershell
npm ci
npm run tauri dev
```

运行测试和构建 Windows x64 安装包。

```powershell
npm test
cargo test --manifest-path src-tauri/Cargo.toml --locked
npm run tauri build
```

在 Windows x64 工具链下，NSIS 安装程序位于 `src-tauri/target/release/bundle/nsis/`，独立运行文件位于 `src-tauri/target/release/beidanci.exe`。
