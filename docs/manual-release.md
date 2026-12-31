# 手动构建发布文件

本文按平台构建拾词的 GitHub Release 文件。先完成共同准备，再按需要选择平台。所有命令均在项目根目录执行。

当前发布包含以下文件。版本号取自 `src-tauri/tauri.conf.json`。Windows 脚本每次构建一个版本时，同时生成该版本的安装包和便携包。Linux 脚本每次构建一个版本时生成一个 DEB。

| 平台 | 版本 | 发布文件 |
| --- | --- | --- |
| Windows x64 | 完整版 | `beidanci-full-x64-setup.exe` |
| Windows x64 | 完整版 | `beidanci-full-x64-portable.zip` |
| Windows x64 | 精简版 | `beidanci-lite-x64-setup.exe` |
| Windows x64 | 精简版 | `beidanci-lite-x64-portable.zip` |
| Linux x64 | 完整版 | `beidanci-full-x64.deb` |
| Linux x64 | 精简版 | `beidanci-lite-x64.deb` |
| Android ARM64 | 完整版 | `beidanci-full-android-arm64-v8a-debug.apk` |
| Android ARMv7 | 完整版 | `beidanci-full-android-armeabi-v7a-debug.apk` |

Android 发布文件是调试构建，使用调试证书签名。`npm run android:build` 生成的通用 APK 用于本地验证，不在上述发布清单中。

## 准备源码和词库

1. 在 Windows 和 Linux 构建机上检出同一个提交。记录提交号和工作区状态。

	```text
	git rev-parse HEAD
	git status --short
	```

   如果工作区有改动，记录改动内容。确认两台机器使用相同的源码。`reference/dict-master.zip` 是不跟踪的构建输入。

2. 核对 `package.json`、`src-tauri/Cargo.toml` 和 `src-tauri/tauri.conf.json` 中的版本号。确认三个版本号一致。

3. 在每台需要构建完整版或 Android APK 的机器上，将 [指定的词库快照](https://github.com/kajweb/dict/archive/3992bcb94c800a2fd38a9fd6ff95b2353e755363.zip) 保存为项目根目录下的 `reference/dict-master.zip`。精简版无需词库。

4. 安装 Node.js 22、Rust、Python 3、Git 和平台构建依赖。按 [本地开发指南](development.md) 准备 Windows 或 Linux 环境。Android 还需要 [Android 开发与验证](android.md) 中的 SDK、NDK 和 OpenSSL。

5. 在每台构建机的项目根目录安装锁定的 Node 依赖，并运行测试。

   如果设置了指向其他位置的 `CARGO_TARGET_DIR`，先确认 `src-tauri/target` 目录存在。Git 同步测试会在该目录中创建临时仓库。

	```text
	npm ci
	npm test
	cargo test --manifest-path src-tauri/Cargo.toml --locked
	```

6. 记录 Node、npm、Rust、Python 和系统版本。Android 构建还要记录 JDK、SDK、NDK 和 Gradle 版本。

	```text
	node --version
	npm --version
	rustc -vV
	cargo --version
	python --version
	```

   Linux 使用 `python3 --version`。如果 Android 使用独立的 Rust 工具链，还要在设置 Android 环境变量后再次记录 `rustc -vV`。

桌面和 Android 发布包都包含离线语音。首次准备语音资源时需要下载固定版本的输入。资源缓存位于 `release/.speech-cache`。桌面构建在缓存齐全后可设置 `BEIDANCI_SPEECH_OFFLINE=1`，禁止下载语音资源。

## 构建 Windows 文件

在 Windows x64 的 PowerShell 中执行。本机需要 Rust MSVC 工具链、Visual Studio C++ Build Tools 和 WebView2。发布脚本还需要 MSVC x64 可再发行 DLL。如果脚本找不到 DLL，按 [本地开发指南](development.md#构建发布包) 设置 `VCToolsRedistDir`。

1. 为本次候选创建新目录。以下命令不会使用默认的 `release/<版本号>` 目录。如果目标目录已存在，改用新目录名。

	```powershell
	$version = (Get-Content -Raw src-tauri/tauri.conf.json | ConvertFrom-Json).version
	$env:BEIDANCI_RELEASE_DIR = Join-Path (Get-Location).Path "release\$version-manual"
	New-Item -ItemType Directory -Path release -Force | Out-Null
	New-Item -ItemType Directory -Path $env:BEIDANCI_RELEASE_DIR -ErrorAction Stop
	```

2. 构建完整版。

	```powershell
	npm run release:full
	```

   确认输出目录中有 `beidanci-full-x64-setup.exe` 和 `beidanci-full-x64-portable.zip`。

3. 构建精简版。

	```powershell
	npm run release:lite
	```

   确认输出目录中有 `beidanci-lite-x64-setup.exe` 和 `beidanci-lite-x64-portable.zip`。只需要其中一个版本时，执行对应命令即可。

4. 顺序执行两条命令。两版共用中间构建目录。`npm run release` 也会顺序构建两版。

## 构建 Linux 文件

在 Linux x64 构建机的终端中执行。项目文档以 Linux Mint 22 和 Ubuntu 24.04 为构建环境。先安装 Node.js 22、Rust、Python 3 和 Git，再安装以下系统依赖。

```bash
sudo apt install build-essential pkg-config libwebkit2gtk-4.1-dev \
	libgtk-3-dev libayatana-appindicator3-dev librsvg2-dev libssl-dev libdbus-1-dev
```

1. 确认机器架构是 `x86_64`。

	```bash
	uname -m
	```

2. 为本次候选创建新目录。如果目录已存在，改用新目录名。`mkdir` 失败时停止，不要继续构建。

	```bash
	version=$(node -p "require('./src-tauri/tauri.conf.json').version")
	export BEIDANCI_RELEASE_DIR="$PWD/release/${version}-manual"
	mkdir -p release
	mkdir "$BEIDANCI_RELEASE_DIR"
	```

3. 分别构建完整版和精简版。

	```bash
	npm run release:full
	npm run release:lite
	```

   确认输出目录中有 `beidanci-full-x64.deb` 和 `beidanci-lite-x64.deb`。只需要其中一个版本时，执行对应命令即可。

4. 在 Linux 构建机上检查包信息。

	```bash
	dpkg-deb --info "$BEIDANCI_RELEASE_DIR/beidanci-full-x64.deb"
	dpkg-deb --info "$BEIDANCI_RELEASE_DIR/beidanci-lite-x64.deb"
	```

## 构建 Android 单架构 APK

以下步骤在 Windows PowerShell 中执行。使用同一个 PowerShell 窗口完成资源准备、构建和归档。不要与桌面打包或其他 Android 构建并行执行，构建过程会改写 `dist` 和中间目录。

Android 环境变量只在当前 PowerShell 窗口中使用。完成本节后，在新窗口中执行后续桌面构建。

### 准备 Android 工具链

1. 按 [Android 开发与验证](android.md) 安装 SDK、NDK、JDK、Android Rust 目标和各架构的静态 OpenSSL。本文使用该文档中的本机路径。其他机器需要替换路径。

2. 如果尚未在当前 PowerShell 窗口中设置候选目录，执行以下命令。可以与本次 Windows 文件共用候选目录。

	```powershell
	$version = (Get-Content -Raw src-tauri/tauri.conf.json | ConvertFrom-Json).version
	$env:BEIDANCI_RELEASE_DIR = Join-Path (Get-Location).Path "release\$version-manual"
	New-Item -ItemType Directory -Path $env:BEIDANCI_RELEASE_DIR -Force | Out-Null
	```

   如果目录已有同名 APK，改用新目录。下面的复制命令会在发现同名文件时停止。

3. 设置本机的 Android SDK、NDK、Gradle 和独立 Rust 工具链。

	```powershell
	$env:ANDROID_HOME = 'D:\Develop\tools\Android\Sdk'
	$env:NDK_HOME = Join-Path $env:ANDROID_HOME 'ndk\28.2.13676358'
	$env:GRADLE_USER_HOME = 'D:\Develop\tools\Android\Gradle'
	$env:RUSTUP_HOME = 'D:\Develop\tools\Android\Rust\rustup'
	$rustBin = 'D:\Develop\tools\Android\Rust\cargo\bin'
	$env:Path = $rustBin + ';' + (Join-Path $env:ANDROID_HOME 'platform-tools') + ';' + $env:Path
	rustc -vV
	java -version
	```

   如果使用另一套 rustup，设置对应的 `RUSTUP_HOME` 和 `Path`。确认工具链已经安装 `aarch64-linux-android` 和 `armv7-linux-androideabi` 目标。

4. 设置两个 Android 目标的 OpenSSL 路径。每个目标目录需要包含 `libssl.a`、`libcrypto.a` 和 `include/openssl`。

	```powershell
	$sslRoot = 'D:\Develop\tools\Android\openssl\4.1.0-android'
	foreach ($target in @('aarch64-linux-android', 'armv7-linux-androideabi')) {
		$prefix = $target.ToUpper().Replace('-', '_') + '_OPENSSL_'
		$dir = Join-Path $sslRoot $target
		[Environment]::SetEnvironmentVariable($prefix + 'NO_VENDOR', '1', 'Process')
		[Environment]::SetEnvironmentVariable($prefix + 'STATIC', '1', 'Process')
		[Environment]::SetEnvironmentVariable($prefix + 'LIB_DIR', $dir, 'Process')
		[Environment]::SetEnvironmentVariable($prefix + 'INCLUDE_DIR', (Join-Path $dir 'include'), 'Process')
	}
	```

5. 设置完整版和 Android 平台，并准备一份本次构建专用的内置语音资源。

	```powershell
	$env:BEIDANCI_EDITION = 'full'
	$env:TAURI_ENV_PLATFORM = 'android'
	$speechDir = Join-Path (Get-Location).Path ('.audit\android-speech-' + [guid]::NewGuid())
	New-Item -ItemType Directory -Path $speechDir -ErrorAction Stop | Out-Null
	$env:BEIDANCI_SPEECH_DIR = $speechDir
	python scripts/speech-pack.py android --bundle-dir $speechDir
	if ($LASTEXITCODE -ne 0) { throw 'Android 语音资源准备失败。' }
	```

   缓存齐全且需要禁止下载时，在 Python 命令末尾加 `--offline`。保留 `$speechDir`，直到所需 APK 都构建完毕。

### 单独构建 ARM64 APK

1. 运行 Tauri CLI。该命令构建完整词库和 `arm64-v8a` 调试 APK。

	```powershell
	node node_modules/@tauri-apps/cli/tauri.js android build --debug --apk --split-per-abi --target aarch64
	if ($LASTEXITCODE -ne 0) { throw 'ARM64 APK 构建失败。' }
	```

2. 核对构建版本和词库数量，再复制 APK 到候选目录。

	```powershell
	$apkDir = 'src-tauri/gen/android/app/build/outputs/apk/arm64/debug'
	$metadata = Get-Content -Raw (Join-Path $apkDir 'output-metadata.json') | ConvertFrom-Json
	$books = @(Get-ChildItem dist/books -Filter '*.json' -File)
	if ($metadata.elements.Count -ne 1 -or $metadata.elements[0].versionName -ne $version -or $books.Count -ne 81) {
		throw '检查 ARM64 APK 版本和完整版词库。'
	}
	$destination = Join-Path $env:BEIDANCI_RELEASE_DIR 'beidanci-full-android-arm64-v8a-debug.apk'
	if (Test-Path -LiteralPath $destination) { throw "文件已存在：$destination" }
	Copy-Item -LiteralPath (Join-Path $apkDir $metadata.elements[0].outputFile) -Destination $destination
	```

### 单独构建 ARMv7 APK

1. 运行 Tauri CLI。该命令构建完整词库和 `armeabi-v7a` 调试 APK。

	```powershell
	node node_modules/@tauri-apps/cli/tauri.js android build --debug --apk --split-per-abi --target armv7
	if ($LASTEXITCODE -ne 0) { throw 'ARMv7 APK 构建失败。' }
	```

2. 核对构建版本和词库数量，再复制 APK 到候选目录。

	```powershell
	$apkDir = 'src-tauri/gen/android/app/build/outputs/apk/arm/debug'
	$metadata = Get-Content -Raw (Join-Path $apkDir 'output-metadata.json') | ConvertFrom-Json
	$books = @(Get-ChildItem dist/books -Filter '*.json' -File)
	if ($metadata.elements.Count -ne 1 -or $metadata.elements[0].versionName -ne $version -or $books.Count -ne 81) {
		throw '检查 ARMv7 APK 版本和完整版词库。'
	}
	$destination = Join-Path $env:BEIDANCI_RELEASE_DIR 'beidanci-full-android-armeabi-v7a-debug.apk'
	if (Test-Path -LiteralPath $destination) { throw "文件已存在：$destination" }
	Copy-Item -LiteralPath (Join-Path $apkDir $metadata.elements[0].outputFile) -Destination $destination
	```

构建所需 APK 后，可删除本次创建的语音资源目录。先检查输出的路径，确认是上面生成的目录。

```powershell
$speechDir
Remove-Item -LiteralPath $speechDir -Recurse -Force
Remove-Item Env:BEIDANCI_SPEECH_DIR
```

### 检查 Android 文件

如果只构建了一个架构，只执行对应 APK 的检查命令。内容检查需要先设置 `$checkApk`，再执行目标架构对应的两行命令。

1. 设置 Android Build Tools 路径。按实际安装版本调整 `37.0.0`。

	```powershell
	$buildTools = Join-Path $env:ANDROID_HOME 'build-tools\37.0.0'
	$arm64Apk = Join-Path $env:BEIDANCI_RELEASE_DIR 'beidanci-full-android-arm64-v8a-debug.apk'
	$armv7Apk = Join-Path $env:BEIDANCI_RELEASE_DIR 'beidanci-full-android-armeabi-v7a-debug.apk'
	```

2. 检查应用 ID、版本和 ABI。ARM64 输出应只列出 `arm64-v8a`，ARMv7 输出应只列出 `armeabi-v7a`。应用 ID 应为 `app.beidanci.android`。

	```powershell
	& "$buildTools\aapt.exe" dump badging $arm64Apk
	& "$buildTools\aapt.exe" dump badging $armv7Apk
	```

3. 检查签名。两个新包的证书 SHA-256 摘要必须相同。还要对上一发布版本的 APK 运行相同命令，确认摘要一致。签名不一致时，不能覆盖安装旧包。

	```powershell
	& "$buildTools\apksigner.bat" verify --verbose --print-certs $arm64Apk
	if ($LASTEXITCODE -ne 0) { throw 'ARM64 APK 签名校验失败。' }
	& "$buildTools\apksigner.bat" verify --verbose --print-certs $armv7Apk
	if ($LASTEXITCODE -ne 0) { throw 'ARMv7 APK 签名校验失败。' }
	```

   确认输出中的 v2 签名验证结果为 `true`。构建机必须持有与上一版本相同的调试密钥。默认调试密钥通常位于 Windows 用户目录下的 `.android/debug.keystore`。如果摘要不同，使用原构建机或从安全备份恢复原密钥后重新构建。不要公开密钥文件。

4. 检查两个 APK 的内容。以下命令校验 ZIP、原生库架构、81 本词书的资源路径，以及内置语音文件和运行库的摘要。命令使用刚完成 Android 构建时的 `dist/books`。如果随后构建过精简版，先重新执行 Android 构建。

	```powershell
	$checkApk = @'
	import hashlib
	import json
	import sys
	import zipfile
	from pathlib import Path

	apk_path = Path(sys.argv[1])
	abi = sys.argv[2]
	pins = json.loads(Path('src-tauri/src/speech/local/pico.json').read_text(encoding='utf-8'))
	books = list(Path('dist/books').glob('*.json'))
	assert len(books) == 81, '完整词库应包含 81 本词书'
	app_path = f'lib/{abi}/libbeidanci_lib.so'
	runtime_path = f'lib/{abi}/libonnxruntime.so'
	elf_class, machine = {'arm64-v8a': (2, 183), 'armeabi-v7a': (1, 40)}[abi]
	with zipfile.ZipFile(apk_path) as apk:
		assert apk.testzip() is None, 'APK 内容校验失败'
		libs = sorted(name for name in apk.namelist() if name.startswith('lib/') and name.endswith('.so'))
		assert libs == sorted([app_path, runtime_path]), libs
		app = apk.read(app_path)
		runtime = apk.read(runtime_path)
		for binary in (app, runtime):
			assert binary[:4] == b'\x7fELF' and binary[4:6] == bytes((elf_class, 1))
			assert int.from_bytes(binary[18:20], 'little') == machine
		assert all(('/books/' + book.name).encode() in app for book in books), 'APK 缺少词书路径'
		for name, expected in pins['files'].items():
			data = apk.read(f"assets/speech/{pins['version']}/{name}")
			assert len(data) == expected['bytes'] and hashlib.sha256(data).hexdigest() == expected['sha256'], name
		expected = pins['runtimes'][abi]
		assert len(runtime) == expected['bytes'] and hashlib.sha256(runtime).hexdigest() == expected['sha256']
		assert apk.getinfo(f"assets/speech/{pins['version']}/manifest.json").file_size > 0
		for name in ('CMUdict-LICENSE.txt', 'KittenML-Apache-2.0.txt', 'ONNXRuntime-LICENSE.txt', 'ONNXRuntime-ThirdPartyNotices.txt'):
			assert apk.getinfo(f"assets/speech/{pins['version']}/licenses/{name}").file_size > 0
	print(f'{apk_path.name}: {abi}，词书路径和语音资源校验通过')
	'@
	$checkApk | python - $arm64Apk 'arm64-v8a'
	if ($LASTEXITCODE -ne 0) { throw 'ARM64 APK 内容校验失败。' }
	$checkApk | python - $armv7Apk 'armeabi-v7a'
	if ($LASTEXITCODE -ne 0) { throw 'ARMv7 APK 内容校验失败。' }
	```

5. 在对应架构的设备上安装并验证。先检查设备序列号和支持的 ABI，再将 `<序列号>` 替换为实际值。

	```powershell
	adb devices -l
	adb -s '<序列号>' shell getprop ro.product.cpu.abilist
	adb -s '<序列号>' install -r $arm64Apk
	```

   ARMv7 设备使用 `$armv7Apk`。分别检查首次安装、同签名覆盖升级、词书、学习进度和飞行模式下的本地语音。

## 验证桌面文件

1. 测试升级前备份学习数据。桌面开发版和安装版使用相同的应用标识及本机数据目录。
2. 在 Windows 测试环境分别运行两个 `setup.exe`。检查启动、词书或导入功能、学习流程和离线语音。
3. 将两个便携 ZIP 分别完整解压。在各自目录中运行 `beidanci.exe`，重复检查上述功能。不要只复制 EXE。
4. 在 Linux 测试环境进入候选目录，分别安装两个 DEB。检查启动、词书或导入功能、学习流程和离线语音。

	```bash
	cd "$BEIDANCI_RELEASE_DIR"
	sudo apt install ./beidanci-full-x64.deb
	sudo apt install --reinstall ./beidanci-lite-x64.deb
	```

   第二条命令从同版本完整版切换到精简版。两个版本共用学习数据。

## 汇总并生成摘要

1. 将 Linux 生成的两个 DEB 复制到 Windows 候选目录。确认文件来自同一个源码提交。
2. 在 Windows 项目根目录的 PowerShell 中设置候选目录，并确认八个文件均存在。如果继续使用前面的窗口，可跳过变量设置。

	```powershell
	$version = (Get-Content -Raw src-tauri/tauri.conf.json | ConvertFrom-Json).version
	$env:BEIDANCI_RELEASE_DIR = Join-Path (Get-Location).Path "release\$version-manual"
	$files = @(
		'beidanci-full-x64-setup.exe',
		'beidanci-full-x64-portable.zip',
		'beidanci-lite-x64-setup.exe',
		'beidanci-lite-x64-portable.zip',
		'beidanci-full-x64.deb',
		'beidanci-lite-x64.deb',
		'beidanci-full-android-arm64-v8a-debug.apk',
		'beidanci-full-android-armeabi-v7a-debug.apk'
	)
	foreach ($name in $files) {
		if (-not (Test-Path -LiteralPath (Join-Path $env:BEIDANCI_RELEASE_DIR $name) -PathType Leaf)) {
			throw "缺少发布文件：$name"
		}
	}
	```

3. 生成 `SHA256SUMS.txt`。

	```powershell
	$lines = foreach ($name in $files) {
		$hash = (Get-FileHash -Algorithm SHA256 -LiteralPath (Join-Path $env:BEIDANCI_RELEASE_DIR $name)).Hash.ToLowerInvariant()
		"$hash  $name"
	}
	Set-Content -LiteralPath (Join-Path $env:BEIDANCI_RELEASE_DIR 'SHA256SUMS.txt') -Value $lines -Encoding ascii
	Get-Content (Join-Path $env:BEIDANCI_RELEASE_DIR 'SHA256SUMS.txt')
	```

4. 在 GitHub Release 中上传八个文件和 `SHA256SUMS.txt`。发布说明应写明版本、各平台下载方式和 Android 架构选择方法。上传后核对文件名和摘要。

## 本文的验证范围

本文对应的项目版本为 `0.2.10`，源码提交为 `bcd9ca83514bc45529f3a4e12e19e63143798c78`。构建前仍应以当前检出的配置和脚本为准。

已在独立源码副本中分别执行本文的 ARM64 和 ARMv7 构建命令。两个命令均成功生成 APK。新包通过版本、ABI、签名、词书路径和语音资源检查，签名与 `0.2.9` 候选一致。未连接 Android 设备，设备安装和试听需要在发布前完成。

本次没有重新构建或安装 Windows 和 Linux 发布包。本文的桌面步骤依据项目脚本和已有构建记录整理，发布前需要在对应平台执行并验收。
