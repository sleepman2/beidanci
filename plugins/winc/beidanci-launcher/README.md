# 背单词 Winc 插件

在 Windows 的 Winc 状态栏点击书本图标，即可启动 `beidanci.exe --toggle`。命令面板也提供「背单词：显示或隐藏窗口」。

## 安装

1. 按下文步骤打包插件。在 Winc 0.3.1030 或更新版本中打开「设置 → 插件 → 添加插件 → 选择 ZIP 压缩包」，选择生成的 `beidanci-launcher-1.0.0.zip`。
2. 启用「背单词」并批准清单声明的 PowerShell 启动命令。
3. 打开该插件的设置，在「背单词程序」里选择本机的 `beidanci.exe`。开发构建可选择项目内 `src-tauri\target\release\beidanci.exe` 的绝对路径。移动程序后重新选择路径即可。

## 检查与打包

在项目根目录运行以下命令。若使用未加入 `PATH` 的便携版 Winc，请直接调用它的 `winc.exe`。

```powershell
winc plugin check .\plugins\winc\beidanci-launcher
winc plugin pack .\plugins\winc\beidanci-launcher -o .\plugins\winc\beidanci-launcher-1.0.0.zip
```

清单中的 `executable` 是本机文件设置，经 `BEIDANCI_EXE_PATH` 传给固定的启动命令，文件路径作为数据处理。`permissions` 与 `commands` 中的 PowerShell 参数必须一致。后台命令启动应用后立即返回，方便再次点击切换窗口。ZIP 内只有插件清单、说明和图标。
