# 默认内置离线语音候选验收

2026 年 12 月 30 日，基于拾词 `0.2.8` 的当前源码构建 Windows x64、Linux x64 和 Android 候选。产物在 `release/0.2.8/tts-bundled-candidate/`，每个包附 SHA-256。该目录是本轮交付入口。

## 设置页

已有在线配置时，从已保存的离线模式下拉选择「高级在线语音」，界面立即显示保存的服务地址、音色和密钥状态。「测试连接」和「试听例句」可当场点击。切换下拉框本身没有请求。两颗按钮使用保存的配置合成固定例句。修改地址、音色或密钥后需要保存才能使用新配置。保存在线模式后，学习发音和音色查询可以联络服务。

Windows Rust 回归 86 项通过，按原标记跳过 7 项。Linux Rust 87 项通过，按原标记跳过 7 项。前端 123 项通过。回环测试断言使用保留的凭据、没有设置或缓存写入、旧版本拒绝、过期响应丢弃。Linux 真实应用收到两次独立的 MP3 请求，测试显示成功，试听播完，保存的模式仍为离线。覆盖旧在线数据库的启动测试保留了在线模式、地址、音色、共享偏好和密钥引用。

## 构建与体积

所有候选均含模型、词表、词典、Eleanor 音色、许可和平台对应的 ONNX Runtime。Windows 另随包提供 ORT 依赖的四个 x64 VC++ DLL。运行拾词仍需要 WebView2。Android 通用 APK 的原生运行库按 ABI 放置，应用 ID、版本和调试签名沿用上一候选。

| 发布物 | 完整版 | 精简版 |
|---|---:|---:|
| Windows NSIS | 48.49 MiB | 14.23 MiB |
| Windows 便携 ZIP | 51.11 MiB | 17.29 MiB |
| Windows 解包的应用文件逻辑大小 | 70.86 MiB | 37.05 MiB |
| Linux DEB | 54.80 MiB | 20.98 MiB |
| Linux 解包实际分配 | 80.00 MiB | 46.19 MiB |
| Android 通用调试 APK | 211.35 MiB | — |

Windows 核对 NSIS 和便携 ZIP 的内置资源摘要。从两份 NSIS 解包资源，经同源码 Rust 原生探针各合成 9 条 WAV，音频与对应缓存逐条字节一致。冷合成首个样本约为 800 和 923 ms。该计时覆盖合成命令行。系统安装和真实桌面音频仍按用例复验。

Linux Mint 22.3 x64 在仅开放回环的网络命名空间内用全新用户数据启动两版 DEB 的原始程序。两版首次进入设置即默认离线，直接试听并输出 PCM。应用数据目录未写入独立组件副本。单次完整版和精简版冷试听至虚拟输出分别为 618.22、793.12 ms。进程树 PSS 从 412.20、415.54 MiB 增至 500.00、515.40 MiB。该轮测量使用虚拟显示和 PulseAudio。

Android 的最终 APK 通过 ZIP CRC、三个 ABI 的 ELF、内置文件 SHA-256 和签名方案 v2 校验。Android 15 ARM64 手机用该 APK 全新安装，验证默认离线、试听、学习页点播、后台停止和恢复、重启及两颗在线按钮。以 ARMv7 覆盖同一 APK 后，试听和 WAV 缓存字节对比通过。Android 15 x86_64 模拟器在仅回环宿主中验证了全新安装、默认离线、真实 Web Audio 启播、WAV 缓存与重启。

Android 手机 ARM64、ARMv7 包安装目录实际分配分别为 320.70 和 303.57 MiB。ARM64 应用主进程 PSS 由 170.77 增至 285.03 MiB，ARMv7 首播后的 PSS 为 282.73 MiB。学词流程实测以 ARM64 为主。两种手机 ABI 的首次单词试听到 Web Audio 启播分别约为 2.22、2.47 秒，x86_64 模拟器为 0.81 秒。以上 Android 时延为播放事件口径。模拟器隔离外网，手机实测对在线功能使用 ADB 回环。

## 原始证据和范围

候选目录的 `linux-bundled-evidence.zip` 保存实机界面、回环请求、音频和包清单。Windows `windows-bundled-evidence.zip` 包含命令行探针、WAV 与缓存测试记录。Android 手机与模拟器证据分别在 `android-phone-bundled-evidence.zip` 与 `android-x64-bundled-evidence.zip`。`build-and-regression.zip` 保存 Windows 和 Android 构建及回归日志。

本轮支持内部试用。发布签收仍需 Windows 清洁系统安装和桌面实播、三端实体输出时延复验和发音人工听审。历史安装方式和之前的 108 条用例结果保留在[原验收记录](acceptance.md)。
