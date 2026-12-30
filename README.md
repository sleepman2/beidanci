# 拾词

拾词是一个本地英语词汇学习应用。选择内置词库或导入自己的词本后，可以按组学习新词、复习到期单词，并在退出后继续上一次的练习。Windows x64 提供安装版和独立运行版，Android 调试版的构建和安装见 [Android 开发与验证](docs/android.md)。

## 下载

在 [GitHub Releases](https://github.com/sleepman2/beidanci/releases/latest) 下载 Windows x64、Linux x64 或 Android 调试版。`v0.2.9` 的 Android 附件是 `beidanci-full-android-debug.apk`。后续版本按 ARM64 和 ARMv7 分别提供安装包，选择方法见 [Android 发布规则](docs/android.md#github-release-发布规则)。

| 版本 | 安装版 | 独立运行版 |
| --- | --- | --- |
| 完整版，内置 81 本离线词书 | `beidanci-full-x64-setup.exe` | `beidanci-full-x64-portable.zip` |
| 精简版，自行导入词本 | `beidanci-lite-x64-setup.exe` | `beidanci-lite-x64-portable.zip` |

安装版运行安装程序后，从开始菜单打开拾词。独立运行版解压到自己的文件夹，双击 `beidanci.exe`。两个版本使用同一份本机学习数据。切换版本前请从系统托盘退出拾词，已经创建的任务可以在任一版本中继续学习。

### Linux 桌面

在 Linux Mint 22 或 Ubuntu 24.04 的 x64 桌面上，从上方的 GitHub Releases 下载 Debian 安装包。也可按[本地开发指南](docs/development.md#构建发布包)自行构建。进入安装包所在目录，选择一个版本安装。

- 完整版含 81 本词书，运行 `sudo apt install ./beidanci-full-x64.deb`。
- 精简版支持导入词本，运行 `sudo apt install ./beidanci-lite-x64.deb`。

同版本切换时，先退出拾词，再运行 `sudo apt install --reinstall ./目标包名.deb`。两个版本共用学习数据。

在应用菜单中打开「拾词」。关闭主窗口会保存学习进度，并按同步设置退出。X11 下可用 `Ctrl + Alt + B` 或 `beidanci --toggle` 隐藏和恢复窗口。Wayland 下窗口置顶和最小化后切换的行为受桌面合成器限制。

## 使用

1. 在首页或「学习任务」中创建任务。完整版可以点击「选择内置词库」，按分类、书名、考试缩写或教材版本查找词书。两个版本都可以点击「选择文件」导入本地 JSON 或 JSONL 词本。
2. 选择每组 10、15 或 20 个词，按词本顺序学习或随机抽取，也可以启用拼写测试。
3. 完成选择释义、看词想义和看义想词等练习。拾词用 FSRS 安排复习时间，首页显示当前任务的到期复习和最近一周的学习统计。
4. 学习时可将单词加入熟词本。熟词在所有任务中共用，可以在熟词本里搜索或取消标记。

Windows 支持学习浮窗及系统托盘。按 `Ctrl+Alt+B` 可显示或隐藏主窗口，前提是该快捷键未被其他程序占用。

### 在另一台电脑上继续学习

1. 在第一台电脑上打开**数据同步**，选择一种服务。为拾词指定独立的同步目录，默认目录为 `beidanci`。
   - **WebDAV** 填写服务地址、用户名和密码。服务需要支持强 ETag 和条件写入。
   - **S3 兼容存储** 填写存储桶所在区域的服务根地址、区域、存储桶、Access Key ID 和 Secret Access Key。服务需要支持路径式寻址和条件写入。
   - **Git 仓库** 可连接 GitHub、Gitee、GitLab 或自建 Git 服务。桌面端先安装系统 Git，再填写私有仓库的 HTTPS 或 SSH 克隆地址、分支和同步目录。SSH 地址支持 `ssh://git@host/path` 和 `git@host:path`。
2. 点击**测试连接**。验证通过后，点击**保存并同步**，等待显示“已同步”。
3. 在另一台电脑上连接同一服务和目录。使用 S3 时选同一存储桶，使用 Git 时选同一仓库和分支。WebDAV 和 S3 的密钥保存在 Windows 凭据管理器或 Linux 系统密钥环中。
4. 如果两边已有学习记录，先核对任务数、已学词数和熟词数，再选择**合并双方数据**或指定要保留的一侧。返回首页，选择**继续学习**或**继续复习**。

拾词同步任务、词本、答题历史、熟词、复习计划和当前题面。外观、发音设置和音频缓存保留在本机。

使用 Git 时，先在每台电脑的系统 Git 中完成 HTTPS 认证，或配置 SSH 密钥并核对、信任主机密钥。测试连接只做读取，首次实际推送会确认分支写入权限。已配置旧版 GitHub 同步时，设置页会填入原仓库的 HTTPS 克隆地址。确认分支和同步目录相同后，点击「保存并同步」即可沿用原云端记录、本机基线和恢复点。

点击首页的云图标或设置页的**立即同步**可手动同步。启动、收起到托盘、恢复窗口和退出前的自动同步可分别关闭。断网时进度保存在本机，联网后再次同步即可补传。

需要撤销覆盖时，在执行同步的电脑上打开**数据同步 → 本机恢复点**。每个同步目标保留最近六份恢复点。确认恢复会用选中的版本替换本机和云端的学习数据。云端按内容分块保存，旧块会继续占用空间。

首次升级会在原数据库旁生成 `vocabulary.db.pre-sync-v1.bak`，再为历史任务和答题记录补上跨设备标识。若需回到升级前的状态，先从托盘退出拾词，另存当前数据库，再将备份复制为 `vocabulary.db`。重新启用同步前先核对本地记录。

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

词本、学习记录和设置保存在本机 SQLite 数据库中。Windows 路径为 `%LOCALAPPDATA%\app.beidanci.desktop\vocabulary.db`。Linux 默认路径为 `~/.local/share/app.beidanci.desktop/vocabulary.db`，设置了 `XDG_DATA_HOME` 时以该目录代替 `~/.local/share`。学词和复习可以离线进行。

#### 本地离线语音

Windows、Linux 和 Android 的发布包内置 Kitten TTS 2 Pico INT4，可用 Eleanor 音色离线朗读英语。全新安装默认使用本地语音。覆盖升级延续已保存的模式，进入「发音设置」可试听并切换。Windows 便携版解压整个 ZIP 后运行 `beidanci.exe`。发布包的构建方法见[开发指南](docs/development.md#构建发布包)。

离线发音在本机计算，预取可在设置里关闭。开启时准备当前题和下一题的单词及首条有效英文例句。最近的 WAV 缓存在内存中，最多 32 条、合计 2 MiB，空闲 30 秒后释放。遇到无法确定的读音或组件异常时，手动点播会显示原因，应用不会自动向在线服务发送文本。

#### 高级在线语音

选择「高级在线语音」后填写兼容 `/v1/audio/speech` 的 Edge TTS 服务地址，选择音色和语速。若服务要求 Bearer 密钥，可在设置中输入并保存。Linux 保存同步和发音密钥需要已解锁的 Secret Service 密钥环，例如 GNOME Keyring。切到离线时保留在线地址、音色和密钥。下拉切回在线后，可直接通过已保存的配置测试连接和试听例句。保存在线模式后，学习页和音色查询才使用在线服务。

在线模式配置服务后，即使关闭自动播放，学习页也会为当前题及后四题准备单词和首条有效英文例句。缓存未命中时会把相应英文发送至配置的服务。其他例句在点播或触发自动朗读时生成。收起到托盘会暂停新的后台请求，退出学习会清空待办，已发出的请求可以完成。清空服务地址并保存即可停用联网发音。

点播时，正在生成的内容会显示旋转图标，准备好后恢复喇叭并播放。重复点击共用一次合成。缓存按写入顺序保留最近的音频，最多 128 条，MP3 数据合计不超过 2 MiB。数据库文件还包含学习记录、索引及可复用的空间。

#### TTS 服务选项

- **`travisvn/openai-edge-tts`** 可用 Docker 部署，提供拾词所需的 OpenAI 兼容合成接口。容器与拾词运行在同一台电脑且映射到 `5050` 端口时，在「服务地址」填写 `http://localhost:5050/v1`。启用鉴权时，在「API 密钥」填入容器配置的 `API_KEY`。[Docker Hub 部署说明](https://hub.docker.com/r/travisvn/openai-edge-tts)
- **`DIYgod/cloudflare-edge-tts`** 在 Cloudflare Workers 上运行，原生合成接口为 `POST /tts`。接入拾词时，需通过适配层提供 `POST /v1/audio/speech`，把请求中的 `input` 映射为 `text`，转发音色并返回 MP3。要使用「获取音色」，还需提供 `GET /v1/voices`，将上游音色的 `ShortName` 映射为 `id`。在拾词中填写适配服务的地址。[项目说明](https://github.com/DIYgod/cloudflare-edge-tts)

填好配置后，点击「测试连接」或「试听例句」，然后点击「保存设置」即可在学习页使用发音。未填写服务地址时，学习页会提示「发音服务未配置」。

## 本地开发

前端使用 Vue 3、TypeScript、Pinia 和 Vite，桌面端使用 Tauri 2、Rust 和 SQLite。

环境安装、本地启动、测试验证、常见启动问题及处理方案见 [本地开发指南](docs/development.md)。

## Winc 插件

使用 Winc 的用户可以从状态栏显示或隐藏拾词窗口。插件源码和打包步骤见 [Winc 插件说明](plugins/winc/beidanci-launcher/README.md)。

## 许可证

拾词应用源码采用 [MIT 许可证](LICENSE)。第三方词库和依赖各自适用其原有的权利声明及许可条款。
