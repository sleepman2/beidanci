# 拾词

拾词是一个面向 Windows 的本地英语词汇学习应用。选择内置词库或导入自己的词本后，可以按组学习新词、复习到期单词，并在退出后继续上一次的练习。

## 下载

在 [GitHub Releases](https://github.com/sleepman2/beidanci/releases/latest) 下载 Windows x64 版本。

| 版本 | 安装版 | 独立运行版 |
| --- | --- | --- |
| 完整版，内置 81 本离线词书 | `beidanci-full-x64-setup.exe` | `beidanci-full-x64-portable.zip` |
| 精简版，自行导入词本 | `beidanci-lite-x64-setup.exe` | `beidanci-lite-x64-portable.zip` |

安装版运行安装程序后，从开始菜单打开拾词。独立运行版解压到自己的文件夹，双击 `beidanci.exe`。两个版本使用同一份本机学习数据。切换版本前请从系统托盘退出拾词，已经创建的任务可以在任一版本中继续学习。

## 使用

1. 在首页或「学习任务」中创建任务。完整版可以点击「选择内置词库」，按分类、书名、考试缩写或教材版本查找词书。两个版本都可以点击「选择文件」导入本地 JSON 或 JSONL 词本。
2. 选择每组 10、15 或 20 个词，按词本顺序学习或随机抽取，也可以启用拼写测试。
3. 完成选择释义、看词想义和看义想词等练习。拾词用 FSRS 安排复习时间，首页显示当前任务的到期复习和最近一周的学习统计。
4. 学习时可将单词加入熟词本。熟词在所有任务中共用，可以在熟词本里搜索或取消标记。

应用支持学习浮窗及系统托盘。按 `Ctrl+Alt+B` 可显示或隐藏主窗口，前提是该快捷键未被其他程序占用。

### 外观与主题

在「外观设置」中可以从 8 套内置主题里分别选择日间和夜间配色，也可以选择「跟随系统」，让拾词随 Windows 切换。点击「新建主题」即可调色并实时预览。

创建、编辑、导入和导出 JSON 主题的方法及颜色字段说明见[主题说明书](docs/themes.md)。主题选择和自定义交互参考了 [Winc](https://github.com/DEEIX-AI/Winc)。

### 内置词库来源

完整版收录 [kajweb/dict](https://github.com/kajweb/dict) 的 [book 目录](https://github.com/kajweb/dict/tree/3992bcb94c800a2fd38a9fd6ff95b2353e755363/book) 中的 81 本词书，书名和标签来自该项目的 `bookLists.txt`。感谢原项目作者整理分享。词库资料的权利归相应权利人所有。

精简版用户也可以单独下载需要的词本 ZIP，解压出其中的 `.json` 文件，通过「学习任务 → 创建任务 → 选择文件」导入。下载整个仓库时，先解压外层，再解压 `book` 目录中所选的词本。

拾词对同一本内的重复词头合并释义、例句和短语，保留首次出现的拼写及顺序。列表显示合并后的有效词数。原始数据中的 203 处不完整例句使用 AI 补写的双语内容，另修正了 6 处中英颠倒或缺少英文的例句。构建和导入时按词头和双语原文离线匹配。其他未识别的残缺记录会提示具体位置，方便修正后重新导入。

### 词本格式

JSON 文件使用对象数组，JSONL 文件每行写一个对象。通用格式要求 `word` 和 `meaning` 为非空字符串。可选字段包括 `phonetic`、`uk`、`sentences`、`phrases`、`mnemonic` 和 `definition`。例句和短语使用含 `en`、`zh` 字段的对象数组。应用也能导入采用 `headWord` 和 `content.word.content` 结构的有道词本。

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

#### 用大模型转换其他格式的词表

如果词表来自 Excel、CSV、TSV、Markdown 表格或纯文本，可以复制下面的提示词，再粘贴词表或上传原文件。把模型返回的 JSON 保存为 UTF-8 编码的 `词本.json`，在拾词里通过「新建任务 → 选择文件」导入。

```text
请将我提供的词表转换为拾词可导入的 JSON 词本。

1. 每个词条必须包含两个非空字符串字段。`word` 是英文单词或短语，`meaning` 是中文释义。保留原有拼写、词性和释义。同一词条有多个释义时，用中文分号连接。如果源数据只有英文词头，请补上常用中文释义。跳过表头、空行和无法辨认的词条。
2. 源数据有音标、助记或英文释义时，可分别写入 `phonetic`（通用或美式音标）、`uk`（英式音标）、`mnemonic`、`definition`，值都用字符串。源数据有双语例句或短语时，可写入 `sentences` 或 `phrases`，值为对象数组，每个对象都有非空字符串 `en`（英文）和 `zh`（中文）。缺失的可选字段直接省略，禁止输出 null 或不完整的双语条目。
3. 保留原表顺序。比较词头时去掉首尾空白并忽略大小写，重复时保留首次拼写并合并不同释义。跳过名为 `__proto__` 或 `constructor` 的词头，保留英文单词 `prototype`。
4. 只输出一个非空的合法 JSON 数组。使用双引号，不加 Markdown 代码围栏、说明文字、注释或尾逗号。如果没有可转换的词条，请说明需要补充什么。

如果原表中有 trail（小径）和 lighthouse（灯塔），输出为
[{"word":"trail","meaning":"小径"},{"word":"lighthouse","meaning":"灯塔"}]

原始词表
（把词表粘贴在这里，或使用我上传的文件）
```

### 数据和发音

词本、学习记录和设置保存在本机 SQLite 数据库 `%LOCALAPPDATA%\app.beidanci.desktop\vocabulary.db` 中。学词和复习可以离线进行。

发音为可选功能。在语音设置中填入兼容 `/v1/audio/speech` 的 Edge TTS 服务地址，选择音色和语速。若服务要求 Bearer 密钥，可在设置中输入并保存到 Windows 凭据管理器。合成发音时，所选英文单词或例句会发送至配置的服务。

#### TTS 服务选项

- **`travisvn/openai-edge-tts`** 可用 Docker 部署，提供拾词所需的 OpenAI 兼容合成接口。容器与拾词运行在同一台电脑且映射到 `5050` 端口时，在「服务地址」填写 `http://localhost:5050/v1`。启用鉴权时，在「API 密钥」填入容器配置的 `API_KEY`。[Docker Hub 部署说明](https://hub.docker.com/r/travisvn/openai-edge-tts)
- **`DIYgod/cloudflare-edge-tts`** 在 Cloudflare Workers 上运行，原生合成接口为 `POST /tts`。接入拾词时，需通过适配层提供 `POST /v1/audio/speech`，把请求中的 `input` 映射为 `text`，转发音色并返回 MP3。要使用「获取音色」，还需提供 `GET /v1/voices`，将上游音色的 `ShortName` 映射为 `id`。在拾词中填写适配服务的地址。[项目说明](https://github.com/DIYgod/cloudflare-edge-tts)

填好配置后，勾选「启用 Edge TTS」，点击「测试连接」或「试听例句」，然后保存设置。

## 本地开发

前端使用 Vue 3、TypeScript、Pinia 和 Vite，桌面端使用 Tauri 2、Rust 和 SQLite。

在 Windows 上准备 Node.js 22.12 或更新的受支持版本、Rust MSVC 工具链、Microsoft C++ Build Tools 和 WebView2 Runtime。详细步骤见 [Tauri 环境准备文档](https://v2.tauri.app/start/prerequisites/)。

```powershell
npm ci
npm run tauri dev
```

构建完整版时，将 [kajweb/dict 的对应快照](https://github.com/kajweb/dict/archive/3992bcb94c800a2fd38a9fd6ff95b2353e755363.zip) 保存为 `reference/dict-master.zip`。开发模式检测到压缩包时启用内置词库。精简版只需要项目源码和构建依赖。

运行测试并生成 Windows x64 的两个版本。

```powershell
npm test
cargo test --manifest-path src-tauri/Cargo.toml --locked
npm run release
```

单独构建可运行 `npm run release:full` 或 `npm run release:lite`。安装程序和独立运行压缩包位于 `release/<版本号>/`，如 `release/0.2.5/`。直接运行 `npm run tauri build` 默认生成精简版。

## Winc 插件

使用 Winc 的用户可以从状态栏显示或隐藏拾词窗口。插件源码和打包步骤见 [Winc 插件说明](plugins/winc/beidanci-launcher/README.md)。

## 许可证

拾词应用源码采用 [MIT 许可证](LICENSE)。第三方词库和依赖各自适用其原有的权利声明及许可条款。
