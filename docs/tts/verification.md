# 验证拾词离线发音候选版本

从仓库根目录打开 PowerShell 7。按 [实施阶段](README.md) 执行 [测试用例](cases.md)。每批复制一份 [执行表](cases.csv)。提前记录 [行为约定](contract.md) 的版本、候选门槛和待确认项。下文的目标值供首轮评审。

## 准备环境和测试数据

1. 建立一台可以还原快照的 Windows x64 虚拟机。保留空用户、有旧版数据、缺 VC++、缺 WebView2 四种环境。另选固定的 Windows 实机测首声、CPU 和内存。记录 Windows 版本、CPU 与逻辑核、内存、声卡、输出格式、WebView2 版本和电源计划。
2. 在隔离用户下准备拾词 `0.2.8`。用测试词本创建学习和复习任务，完成一次答题。保存在线音色、非默认语速、测试凭据和 MP3 缓存。退出托盘程序后制作快照。Windows 数据库在 `%LOCALAPPDATA%\app.beidanci.desktop\vocabulary.db`。凭据由系统单独保存。复制数据库时分别覆盖槽位可用和槽位已失效的情况。
3. 建立两个回环服务 A、B。分别绑定 `127.0.0.1:0`，读取各自实际端口。A 提供语音、音色和可延迟的响应。B 捕获错误转发。使用假密钥 K1、K2。用测试替身统计凭据读、写、删，记录端点、请求次数和脱敏字段。音频解码场景使用可完整解码的语音。标头模拟数据只用于协议和缓存单测。
4. 准备无组件、可用 V1、可用 V2、损坏组件、架构不符和版本不符的独立副本。对每一份记录主程序、语音包、模型、声线、读音索引、运行库和桥接层的哈希。故障注入只操作副本。
5. 为同一提交准备无组件基线和候选版。使用相同词库、窗口、音量、设备、学习路径及系统依赖。关闭无关音频与定时同步。测试同步时单独启用隔离的测试端点。

### 恢复固定输入

按 [开发指南](../development.md) 准备 `kajweb/dict` 的 `3992bcb94c800a2fd38a9fd6ff95b2353e755363` 快照。实验使用的 ZIP 的 SHA-256 为 `E8E1D2EABE0251CF15EEB96E5A5BB701F46F46B369AB4A0991AE36A6A6B19D73`。已有同版 `dist/books` 时直接校验索引。缺少词库时在独立构建目录运行以下命令。

~~~powershell
Get-FileHash -LiteralPath reference/dict-master.zip -Algorithm SHA256
$env:BEIDANCI_EDITION = 'full'
npm.cmd run build
(Get-ChildItem -LiteralPath dist/books -File -Filter *.json).Count
~~~

[样本索引](samples.csv) 按 UTF-8 原文计算 SHA-256。`#` 前是相对 `dist/books` 的文件名，后面是从零开始的数组位置和字段。用 Python 3 标准库执行下列只读检查。变量 `texts` 保存了按编号取用的原文。生成用例输入时，先校验哈希，再由被测实现执行规范化。

~~~powershell
@'
import csv, hashlib, json
from collections import Counter
from pathlib import Path

with Path("docs/tts/samples.csv").open(encoding="utf-8-sig", newline="") as source:
	rows = list(csv.DictReader(source))
if [r["id"] for r in rows] != [f"S{i:03}" for i in range(1, 201)]:
	raise ValueError("Expected S001..S200 in order")
counts = Counter(r["kind"] for r in rows)
if counts != {"word": 140, "sentence": 60}:
	raise ValueError(counts)
books, texts = {}, {}
for row in rows:
	name, path = row["source"].split("#/")
	if name not in books:
		books[name] = json.loads((Path("dist/books") / name).read_text(encoding="utf-8-sig"))
	value = books[name]
	for part in path.split("/"):
		value = value[int(part)] if isinstance(value, list) else value[part]
	if hashlib.sha256(value.encode("utf-8")).hexdigest() != row["sha256"]:
		raise ValueError(row["id"] + " " + row["source"])
	texts[row["id"]] = value
if len(set(texts.values())) != 200:
	raise ValueError("Duplicate input")
print(len(books), "books", len(texts), "samples", dict(counts))
print(dict(Counter(r["group"] for r in rows)))
'@ | python -
~~~

本次 81 本词书中有 26 本提供了固定样本。还原结果为 200 条不同文本，其中 140 个单词或短语、60 个句子。编号与分组按下表对应。

| 编号 | 输入和重点 |
|---|---|
| S001 至 S050 | 50 个常用词，以 S001 `apple` 做首次点播 |
| S051 至 S080 | 30 个短词，检查弱辅音、近静音和结尾，重点 S072 `or` |
| S081 至 S110 | 30 个难词，重点 S085 `architecture` 的满幅采样 |
| S111 至 S140 | 10 个孤立词各带两句语境。S112 为 `I can’t read your writing.`，S113 为 `She picked up the letter and read it.` |
| S141 至 S160 | 20 个短语，包含 S149 `read books` |
| S161 至 S180 | 20 个普通句。S170 为 `She said something about leaving town.` |
| S181 至 S200 | 20 个挑战句。S183 和 S185 含 `systematize` 和 `trilobite`。S189 至 S200 覆盖数字、缩写、撇号和标点 |

全库覆盖另跑一遍。对去重词头、短语、例句分别统计总量、全覆盖、未覆盖、待人工复核、拼字和漏词。给每条失败保留来源和目标位置。原型精简词典中 23,882 个词头有 3,225 个覆盖不全，52,397 个例句有 9,644 个覆盖不全。这里统计的是文本覆盖缺口。实际读音另行听审。

## 建立回归基线

先运行仓库现有测试。前两条命令用于定位发音问题，后两条用于回归。

~~~powershell
npm.cmd test -- src/speech/index.test.ts
cargo test --manifest-path src-tauri/Cargo.toml --locked --lib speech::tests::
npm.cmd test
cargo test --manifest-path src-tauri/Cargo.toml --locked
~~~

实施前的 `f045b9f` 基线通过前端 109 项、Rust 56 项，其中包含前端 10 项与 Rust 15 项发音定向测试。`temporary_windows_credential` 需要在隔离账户使用 Windows 凭据管理器，常规套件会跳过。实施后的[本轮验收](acceptance.md)和[逐项判定](results.csv)单独记录每项证据。

### 复测正式发音组件

从完整构建保留 81 本 `dist/books/*.json`。按[开发指南](../development.md#构建离线语音组件)准备当前系统的组件，核对 `release/<版本号>/speech-<系统>/speech/pico-v1/`。确认可用的 Rust 依赖已缓存后，在仓库根目录执行以下两次独立测试。进程级的组件路径与推理会话需要隔离。

~~~powershell
$root = (Get-Location).Path
$out = Join-Path $root ('.audit/tts-retest-' + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $out | Out-Null
$env:BEIDANCI_PHON_FIXTURES = $root
$env:BEIDANCI_PHON_TRACE = Join-Path $out 'trace.json'
$env:BEIDANCI_PHON_COVERAGE = Join-Path $out 'uncovered.jsonl'
$env:BEIDANCI_WAV_OUTPUT = Join-Path $out 'wav'
cargo test --manifest-path src-tauri/Cargo.toml --locked --offline --release --lib speech::local::pronunciation::tests:: -- --ignored --nocapture
if ($LASTEXITCODE -ne 0) { throw '真实词书与读音测试失败' }
cargo test --manifest-path src-tauri/Cargo.toml --locked --offline --release --lib speech::tests::real_offline_speech_pipeline -- --exact --ignored --nocapture
if ($LASTEXITCODE -ne 0) { throw '设置、合成与缓存测试失败' }
if (@(Get-ChildItem -LiteralPath $env:BEIDANCI_WAV_OUTPUT -Filter *.wav).Count -ne 200) { throw '录音缺失' }
~~~

第一轮应执行 5 项。按位置重算不可读数，比较各词书的新增和消除项。第二轮应执行 1 项。输出行按样本编号、后端请求毫秒、仅查缓存毫秒、WAV 字节数、绝对峰值排列。检查回环服务连接为零、试听与学习缓存隔离、未知词明确失败、每条命中与原始 WAV 字节相同。另用播放器和系统回环测首声。Linux 可用相同环境变量和 Cargo 命令复跑。

### 按用例完成一次失败、修复和回归

1. 一次选一个可观察行为。复用 [Rust 测试](../../src-tauri/src/speech/tests.rs) 的 `configured_database`、`mp3_with_len` 和 `TcpListener`。前端复用 [播放测试](../../src/speech/index.test.ts) 的 `FakeAudio`、`pendingAudio` 和 `vi.useFakeTimers`。
2. 把用例编号放进测试描述或用例映射。先跑新增断言，记录失败命令、构建、输入及实际差异。排除夹具损坏、依赖和环境错误。对旧版没有入口的能力，先在最小可编译入口上断言公开输出。
3. 只改触发失败的分支。用原输入和原断言重跑。保留转绿日志。再整理代码并运行同组及全量测试。涉及版本、缓存、凭据或在线路由时，同时回归 `CFG`、`IPC` 和 `NET`。
4. 对竞态使用可控屏障。以 `QUE-01` 为例，先缓存 `sister`，再让 `teacher` 进入推理并暂停。另发缓存查询。记录“推理已进入、命中已返回、推理获放行”三个事件的顺序。设置超时只为结束失效测试，无论断言成功与否都释放屏障。
5. 运行真实合成、WebView2、安装与听审用例。替身只能证明调用顺序和参数。给每次实机结果绑定正式组件的哈希。

### 复核原型的三个失败信号

以下命令仅读取本机原型归档 `.audit/tts-win`。目录由 Git 忽略。其他开发机可直接按固定索引生成候选数据。归档中 A 代表 Pico，B 代表 Nano。这里的字母与回环服务无关。分开执行三个检查，各自会在旧数据上报错。

**PH-01**　核对词典中的 `read`。这项检查只能复现旧词典缺少变体。正式测试要比较 S112 和 S113 在正序、逆序和重复处理时实际送入模型的音素，再听成品。

~~~powershell
$trial = Get-Content .audit/tts-win/coverage.json -Raw -Encoding utf8 | ConvertFrom-Json
if (!$trial.heteronyms.read) { throw '缺少 read 词典记录' }
if ($trial.heteronyms.read -eq 'ɹˈɛd') { throw "PH-01 #112 needs a long i, the only dictionary entry is $($trial.heteronyms.read)" }
~~~

原始失败为 `PH-01 #112 needs a long i, the only dictionary entry is ɹˈɛd`。S112 需要长元音 /iː/，S113 需要 /ɛ/。

**PCM-02**　逐帧检查原型固定 44 字节头的 S085 文件。正式解码器按 RIFF 块定位数据。满幅点计数使用绝对值至少 32,767 的 PCM 采样。

~~~powershell
$file = '.audit/tts-win/speed/A/085-normal.wav'
$wav = [IO.File]::ReadAllBytes((Resolve-Path $file))
if ([Text.Encoding]::ASCII.GetString($wav,36,4) -ne 'data' -or [BitConverter]::ToInt16($wav,34) -ne 16 -or [BitConverter]::ToUInt32($wav,40) -ne $wav.Length - 44) { throw '原型样本格式不匹配' }
$fullscale = 0
for ($i = 44; $i -lt $wav.Length; $i += 2) {
	if ([Math]::Abs([int][BitConverter]::ToInt16($wav,$i)) -ge 32767) { $fullscale++ }
}
if ($fullscale -ne 0) { throw "PCM-02 architecture 0.9x expected 0 fullscale samples, got $fullscale" }
~~~

原始失败为 `PCM-02 architecture 0.9x expected 0 fullscale samples, got 3`。另查 `speed.csv`，2 倍档也有 3 个满幅点。候选需保存衰减前后的浮点峰值、PCM 峰值和全长音频。

**PERF-02、PERF-03、PERF-04**　复核 Pico 的首声分位数。

~~~powershell
$limits = @{ word = 250; sentence = 800; hit = 80 }
$rows = Import-Csv .audit/tts-win/paired.csv | Where-Object model -eq 'A'
if (@($rows).Count -ne 3) { throw '缺少 Pico 延迟样本' }
$failed = foreach ($row in $rows) {
	$limit = $limits[$row.scene]
	if ([double]$row.p95 -gt $limit) { "$($row.scene) P95 $($row.p95) ms > $limit ms" }
}
if ($failed) { throw ($failed -join ', ') }
~~~

原始失败为 `word P95 382.48 ms > 250 ms, hit P95 158.09 ms > 80 ms`。普通句为 634.17 ms。原型热词共 48 次、普通句 20 次、命中 16 次。扩大样本后重新判定。

### 复核选型数字

在同一归档查看原始统计。安装和占用增量从字节相减后转换为 MiB。首播后驻留增量用 `loaded` 减 `initial`。用 `runA`、`runB` 对照第一轮实验。

~~~powershell
$disk = Import-Csv .audit/tts-win/disk-bytes.csv
$base = $disk | Where-Object code -eq 'base'
foreach ($item in $disk | Where-Object code -ne 'base') {
	[pscustomobject]@{
		model = $item.code
		setupMiB = [Math]::Round(([long]$item.setup - [long]$base.setup) / 1MB, 2)
		usedMiB = [Math]::Round(([long]$item.total - [long]$base.total) / 1MB, 2)
	}
}
Get-Content .audit/tts-win/coverage.json -Encoding utf8 -Raw
Import-Csv .audit/tts-win/startup.csv | Format-Table
Import-Csv .audit/tts-win/paired.csv | Format-Table
Import-Csv .audit/tts-win/memory.csv | Where-Object tag -in 'runA','runB' | Format-Table tag,phase,uss,uss_peak
Import-Csv .audit/tts-win/stress.csv | Format-Table
Import-Csv .audit/tts-win/speed.csv | Where-Object id -eq '085' | Format-Table model,rate,fullscale
~~~

| 原型指标 | Pico INT4 | Nano INT8 |
|---|---:|---:|
| 安装程序增量，MiB | 9.66 | 20.75 |
| 安装和首次运行总增量，MiB | 30.51 | 43.37 |
| 3 次冷点播首声中位数，ms | 750 | 1,132 |
| 热词首声 P95，ms | 382.48 | 574.95 |
| 普通句首声 P95，ms | 634.17 | 1,061.02 |
| 命中首声 P95，ms | 158.09 | 176.43 |
| 第一轮首播后常驻增量，MiB | 152.42 | 166.57 |
| 第一轮使用峰值，全树绝对值，MiB | 306.43 | 413.48 |
| 完整压力批次返回 WAV 次数 | 1,000 | 1,000 |

两款第一轮的首播后常驻增量都超过 150 MiB。原型安装增量来自各一轮完整安装计量。干净系统所需的共享依赖、补齐的词典和新发音索引要在候选包重新计量。Nano 第一轮压力测试在第 556 次后达到 480 秒上限。放宽测试器上限到 1,800 秒后从头完成。原型压力检查只验证文件长度，候选需逐条解码。

## 验证本地与在线分派

1. 在网络可用的隔离测试环境中，先选择在线 A 并保存 K1。查询音色、试听、学习点播各触发一次真实回环请求。验证路径、鉴权、类型和计数。为缓存命中用例预先保留一条有效 MP3。
2. 保留 A 和 K1，切换并保存本地。重置计数，确保请求使用新的未缓存文本。执行手动、自动、预取、试听、查音色、挂起恢复、组件故障、重启和直接 IPC 调用。记录发起端请求数、A 和 B 的收到数、凭据读取和在线缓存访问。
3. 让一次在线请求停在派发前，另一次停在服务端已收到后。分别切离线并放行。用成功、普通失败和 429 响应重跑。按 `IPC-08` 至 `IPC-10` 检查模式、缓存与重试。已发出的请求以服务端收到时间和应用派发时间标记。
4. 在已保存本地时编辑在线草稿，验证联网操作受限。明确保存在线 A 后重新点播新的文本。检查 K1 仍可用。再切到 B 验证旧凭据隔离。最后恢复在线 A，主动移除密钥并重启。
5. 全程核对应用计数和回环服务日志。离线期间新增语音上传、音色查询、凭据读取、组件下载、在线重试均须为 0。可达的正对照失败时将本轮标为阻塞。断网装机另测。

## 审校读音并进行盲听

### 生成材料

1. 在同一实现、文本前端、音色和速度下，分别用 Pico 与 Nano 对 200 条输入生成完整 WAV。每条记录样本号、音素与来源、分段数、缓存状态、时长、峰值、满幅点和文件哈希。原音用于波形及听感复核。近静音、合成失败、缺失均保留原编号。
2. 对两款模型分别追加 16 条三档变速测试。编号为 `S001、S008、S051、S052、S061、S072、S085、S090、S112、S113、S141、S155、S161、S168、S177、S183`。每条取 0.5 倍、默认值和 2 倍。每款 48 份，两款合计 96 份。逐条比对时长、词头、词尾和峰值。
3. 保留原音，另制匿名听审副本。沿用 20 ms 有声窗的均方根电平，目标 −23 dBFS，峰值上限 −1 dBFS，增益最多 18 dB。保留真实语速和停顿。随机化题序与每题模型位置。将随机种子、批次、片段 ID、模型和样本映射另存给组织者。
4. 先请两名可判定英语读音的审校者独立评估。对每条先听写或复述，再展示原文和目标词语境。按 [判定表](contract.md) 复核 20 条同形异音例句。先登记允许的美式读音变体。两人分歧由第三人听原音并给出理由。单独记录自动语音识别回转写与人工听审分歧。
5. 按 20 题一组记录自然度和同题偏好。另做 15 分钟连续学习，记录机械感、疲劳、过快、过慢和刺耳片段。提交分数后揭盲。音色偏好单独计 Pico、Nano、无明显差异的人次。

### 记录质量结论

评分表每行代表一名听审者对一个片段的判断。建议使用以下表头。

~~~csv
批次,听审者,样本号,片段ID,语速,首听内容,正确性,错误位置,错误类型,自然度,同题偏好位置,复听原因,裁决结果,原音路径
~~~

| 项目 | 判定办法 |
|---|---|
| 完整性 | 每款分别报实际生成数与 200 的比值。词或短语分母 140，句子分母 60，短词分母 30，双语境分母 20。变速材料单列 |
| 发音 | 标记正确、可接受变体、错误、待裁决、缺音。错误类型含元音、辅音、重音、时态、缩写、数字、漏读、重复、吞音和截断。每类列受影响样本编号 |
| 自然度 | 1 分为难以听懂。2 分为多处断裂或重音突兀。3 分为可听懂但机械感明显。4 分为自然且仅有轻微瑕疵。5 分为语调、重音和停顿自然 |
| 汇总 | 每个样本先合并独立评分，再按组给出平均分和低分清单。偏好按有效配对统计，单列弃权、缺音和无差异。缺失记录保留在完整性分母中 |
| 候选通过线 | 默认档 200 条均完成裁决，确认的教学错读、漏读、截断、满幅和缺音均为 0。两组语境按十对逐一通过。建议自然度总体均值至少 4.0 分，各组均值至少 3.5 分。低于 3 分的样本逐一复听 |
| 模型选择 | 优先验证 Pico。只有在相同前端下，Nano 通过正确性和资源门槛，且听审能指出稳定改善的样本，才提交模型切换建议。人工分数和产品接受标准需单独签收 |

## 测量延迟、安装成本和资源

### 固定时钟和统计口径

- **首声**　使用 Windows 高精度计数器 QPC 对齐前端 `performance.now()` 与后端事件。每轮前后做多次往返校准，用往返最短的一次估算时钟偏移。记录漂移和回环设备。固定音量，旧实验为 25%。先用可识别测试音验证 WASAPI 回环能检出输出，再测静音底噪。底噪越过阈值时重设环境。
- **起止点**　从调用 `speak` 到输出回环第一次出现有效语音。建议连续两个 5 ms 窗均方根达到 −40 dBFS，取首窗起点。保留音频与触发标记供复查。记录请求、入队、查缓存、加载、推理、转换、IPC 返回、播放调用、首声和自然结束。首声延迟包括等待与输出缓冲。
- **完整播放**　每条正常请求等到自然结束再发下一条。只有抢占用例主动中断。原型自动流程约 520 ms 后停止播放。新一轮保存完整音频和播放结束事件。新的检出算法先用相同录音校准，差异单列。
- **分位数**　按模型、设备、场景和轮次分别报告总数、成功、失败、取消、超时、未检出、P50、P95、P99 和最大值。有效时延升序排列，取从 1 开始的第 `ceil(n × q)` 个值。同场景同配置各轮原始记录合并计算总分位数，保留各轮结果。冷点播 10 次时 P95 为最大值。预期出声却未检出或超时即判失败。
- **实时率**　用合成用时除以输出音频时长。两者使用同一时间单位。另列排队、前端调度和音频输出耗时。压力批次独立统计。对照不同模型或参数时交替先后顺序。

### 执行性能场景

| 用例 | 操作和样本量 | 候选目标 |
|---|---|---|
| PERF-01 | 关闭预取。完全退出后重新启动 10 次，界面可操作后首次点播 S001。另测干净安装第一次使用 | 首声 P95 ≤ 1,500 ms。进程启动至界面就绪、模型初始化分别报告 |
| PERF-02 | 会话已热。每轮清缓存，按序播放 S001 至 S110，做 3 轮，共 330 次 | 每次有推理且无命中，首声 P95 ≤ 250 ms |
| PERF-03 | 普通句 S161 至 S180、挑战句 S181 至 S200，每组 5 轮，每轮清缓存。各 100 次 | 普通句 P95 ≤ 800 ms。挑战句另报首声、实时率和分段数 |
| PERF-04 | 预热 S051 至 S060 后循环 10 遍。另预热 S170 后连续重复 16 次。预热调用从统计中剔除 | 两组分别 P95 ≤ 80 ms。命中 100 次与 16 次。新增推理 0 次 |
| PERF-05 | 先缓存 `sister`。预取 `teacher` 开始 50 ms 后分别插入 `sister` 和未缓存的 `apple`，每次还原条件。另按 20 ms 间隔切换 100 次，跑两轮 | 缓存能在推理进行中返回。未命中按前台优先顺序执行。每轮只有最后请求完整播放 |
| PERF-06 | 每种发行方式对基线和候选各做 3 次干净安装，使用相同虚拟机快照。测下载、解压、安装、首次使用、长测及升级暂存 | 对应安装下载增量 ≤ 60 MiB，首次使用总分配增量 ≤ 120 MiB |
| PERF-07 | 预取关闭，基线和候选各 3 轮。按下节规定的时间窗采样 | 加载前增量 ≤ 15 MiB，首播后常驻增量 ≤ 150 MiB，使用峰值增量 ≤ 300 MiB |
| PERF-08 | 关闭忙等和合成缓存。用 S001 至 S110 与 S161 至 S180，分别测 1、2、4 线程且关内存池。再测 2 线程开内存池。各 3 轮 | 比较首声、累计 CPU 和内存。首版建议 2 线程并关闭内存池 |
| PERF-09 | 无组件对照，另设 30 秒、120 秒空闲释放。三组各运行 3 次隐藏与恢复。每组再做一次 2 小时托盘驻留 | 稳定托盘 CPU 增量 ≤ 0.5 个百分点。隐藏后新后台推理为 0。恢复可首播 |
| PERF-10 | 关闭预取和合成缓存。循环 S001 至 S110，满 1,000 次停止。逐条解码，每 100 次统计一次 | 1,000 次均返回有效非静音音频。无崩溃或资源持续泄漏。首末百次分列 |

### 计算磁盘和内存增量

1. **磁盘**　按 1 MiB 等于 1,048,576 字节换算。下载增量等于候选主安装包加必需的语音组件安装包，减同版无组件安装包。若已整合组件则只计一次。另列全套断网介质、共享依赖、便携 ZIP、解压逻辑长度和升级临时峰值。
2. **首次使用**　按文件实际分配空间统计安装目录、语音目录与独立用户目录。嵌套目录只计一次。候选先播放 S001 和 S161。基线打开同一学习界面并完成相同操作，使用无组件路径。等写盘稳定后做差。单列 WebView2、VC++、系统缓存、下载文件和长测后数据。列出三次差值、中位数和最大值。
3. **进程树**　约每 100 ms 采样主程序和所属 WebView2 子进程。按 PID 与创建时间去重。每个采样点相加私有工作集 USS，另列私有提交、主进程、句柄和已加载模块。峰值取同一时刻全树和的最大值。
4. **加载前**　窗口可操作后稳定 5 秒，再取 10 秒 USS 中位数。候选减同轮无组件基线。确认本地模型尚未加载。
5. **常驻与峰值**　首播 S001 结束 2 秒后取 10 秒 USS 中位数，减候选自身加载前中位数。然后连续运行热词和例句场景。使用峰值为首次请求至最后一条结束的最大 USS，减同一加载前中位数。另报绝对峰值。三轮分别保留，建议以最差一轮判定内存及磁盘预算。
6. **释放后**　记录最后一次使用、隐藏、释放、恢复以及再次首声。分别在两种空闲时限到期后 5 秒开始采样 10 秒。对照 30 轮加载释放的会话数、缓存大小、句柄和私有提交。若数值连续增长，跟踪到具体未释放对象。
7. **CPU**　汇总进程树在观测窗内的用户态与内核态 CPU 秒数，除以墙钟秒数与逻辑核数的乘积，再乘 100%。统计退出进程的最后计数。托盘前 150 秒单列，余下时间与等长基线相减。报告百分点差、唤醒和恢复后的重载代价。

每次点播建议保存以下字段。各阶段时间戳统一换算成同一时钟的毫秒值。

~~~csv
批次,构建号,组件哈希,机器,轮次,场景,请求ID,样本号,语速,缓存命中,请求,入队,查缓存完成,加载开始,加载结束,推理开始,推理结束,转换结束,IPC返回,播放调用,首声,自然结束,音频时长,状态,失败原因
~~~

## 在断网环境验证交付

1. 在独立构建目录按同一源码运行 `npm run release`。检查两种版本和 Windows 便携 ZIP 都包含固定版本的内置语音。记录每个产物的 SHA-256，逐文件核对安装与便携的共享资源。
2. 在无开发工具、空用户和空语音缓存的 Windows 快照断开虚拟网卡。分别只安装完整版与精简版应用。精简版从本地导入测试词本。核对 WebView2 依赖，并在未装 Visual C++ 再发行包的快照验证随包 DLL。
3. 正常启动，断言新库默认本地离线，无需先保存即能试听。学习页播放 S001、S161 和新导入的 `sunflower`，重启再播。记录首声、完整性、外联尝试和语音请求。
4. 用包含中文和空格的路径复测便携版。用已有在线的旧库模拟覆盖升级、重装和回退，检查学习记录、地址、凭据引用与发音模式。按 [回退操作](README.md) 验证旧程序重新读取在线端点的行为。
5. 使用可达的回环服务，核对下拉切在线立即显示已保存配置且无请求。点击测试和试听分别产生预期的固定例句请求，保存前学习保持离线。保存之后复测音色查询、在线学习和缓存。按 `REL-04` 核对产物关联。

### 复验 Linux 和 Android

1. Linux x64 在原生桌面系统构建完整、精简两种 DEB。记录发行版、WebKitGTK、音频服务及运行库符号。直接启动随包安装的应用，并在空用户目录验证内置资源和离线冷启动。旧包兼容测试另覆盖程序同级及用户数据目录。
2. Android 按[构建步骤](../android.md)构建标准通用 APK，运行 `apksigner verify --verbose`。对照 [pico.json](../../src-tauri/src/speech/local/pico.json) 核验公共资源和三个 ABI 的 `libonnxruntime.so`，检查 ZIP CRC 和 ELF 目标架构。报告 APK 字节数及相对旧基准的变化。
3. 在授权测试设备或模拟器分别覆盖 ARM64、ARMv7、x86_64。记录系统版本、实际进程 ABI、内存页大小、WebView 与音频设备。测量安装后与首次播放后的包、原生库、数据及缓存分配量。另用同签名覆盖升级验证模式、学习记录和音色。
4. 两平台断网冷启动，复测首次默认离线、试听与学习点播、预取、停止、切题、隐藏和恢复。验证缓存回收以及未知词无在线请求。恢复隔离网络后切到在线草稿，在保存前复测原在线配置的手动测试和试听。保存后验证音色、合成、缓存和 429。保留时间线，逐平台登记 `REL-03`。

## 归档与签收

从执行表重算用例数。阶段 M1 至 M6 应依次为 20、29、20、13、8、18。共 14 组，P0 为 96 条，P1 为 12 条。

~~~powershell
$cases = @(Import-Csv -LiteralPath docs/tts/cases.csv -Encoding utf8)
if ($cases.Count -ne 108 -or @($cases.编号 | Sort-Object -Unique).Count -ne 108) { throw '检查用例编号' }
$cases | Group-Object 阶段 | Select-Object Name,Count
$cases | Group-Object 优先级 | Select-Object Name,Count
$cases | Group-Object 模块 | Measure-Object | Select-Object Count
~~~

每批将以下信息放在同一验收记录中。

| 记录 | 必填内容 |
|---|---|
| 批次 | 代码提交、构建号、发行方式、安装包与组件哈希、模型与词典版本、设备及系统快照 |
| 具体用例 | 编号、执行人、实际结果、状态、证据路径、缺陷号。状态取待执行、通过、部分验证、失败、阻塞或不适用。部分验证须列出缺少的断言、平台或样本量。记录阻塞及不适用原因 |
| 质量与性能 | 审校结果、盲听揭盲表、原音与处理后音频、原始计时、异常、失败次数、各轮分位数和资源曲线 |
| 回归与回退 | 缺陷原始失败、修复提交、相同命令和输入的复验结果、受影响用例、回退所用包及数据核对结果 |
| 签收 | 通过范围、剩余 P1 影响和处理人、待确认决策、产品与测试签收人、日期 |

首轮建议要求所有适用 P0 有通过证据，且产品已确认预算、音质、首发平台、默认模式和发行方式。未执行、阻塞或未裁决的 P0 保持待验。出现教学错读、离线外传、凭据丢失、学习数据损坏或断网首播失败时暂停对应版本分发。修复后保留原失败批次，重新生成受影响产物并补跑关联测试。
