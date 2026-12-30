#!/usr/bin/env python3
"""从固定的上游输入构建拾词 Pico 离线语音包。"""

import argparse
import ast
from contextlib import contextmanager
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile
from typing import NamedTuple
from urllib.request import Request, urlopen
import zipfile


class Pin(NamedTuple):
    """记录固定输入或产物的字节数及 SHA-256。"""

    bytes: int
    sha256: str


class Source(NamedTuple):
    """将缓存目录中的相对路径与固定上游资源关联。"""

    url: str
    pin: Pin


# 资源清单与应用共享，脚本从自身位置定位仓库。
ROOT = Path(__file__).resolve().parent.parent
# 固定 Kitten Pico 修订和 ONNX Runtime 版本。
KITTEN_REV = "a5632deac7d92f6178db814d933eba746a97f2dc"
KITTEN_REPO = "https://huggingface.co/KittenML/kitten-tts-2-pico"
ORT_VERSION = "1.22.0"
ORT_RELEASE = f"https://github.com/microsoft/onnxruntime/releases/download/v{ORT_VERSION}"
ORT_WIN = f"onnxruntime-win-x64-{ORT_VERSION}"
ORT_LINUX = f"onnxruntime-linux-x64-{ORT_VERSION}"

# NPZ、许可和运行库归档不在 Rust 运行时清单中，需要单独固定原料摘要。
VOICES = "A/voices_en.npz"
APACHE_LICENSE = "voice-apache.txt"
CMU_LICENSE = "voice-cmu.txt"
ARCHIVE_SOURCES = {
    VOICES: Source(
        f"{KITTEN_REPO}/resolve/{KITTEN_REV}/voices_en.npz",
        Pin(2089952, "48496124eef320b70ccf741d871e401889597d5e14e15e6b2116bdc6100f1a0c"),
    ),
    APACHE_LICENSE: Source(
        "https://www.apache.org/licenses/LICENSE-2.0.txt",
        Pin(11358, "cfc7749b96f63bd31c3c42b5c471bf756814053e847c10f3eb003417bc523d30"),
    ),
    CMU_LICENSE: Source(
        "https://raw.githubusercontent.com/cmusphinx/cmudict/master/LICENSE",
        Pin(1754, "bd4ce8e44170a5f9f481310ca85c51de3c4f851a65e679b40e603b143bd3542a"),
    ),
    "voice-win.zip": Source(
        f"{ORT_RELEASE}/{ORT_WIN}.zip",
        Pin(72368545, "174c616efc0271194488642a72f1a514e01487da4dfe84c49296d66e40ebe0da"),
    ),
    "voice-linux.tgz": Source(
        f"{ORT_RELEASE}/{ORT_LINUX}.tgz",
        Pin(7798730, "8344d55f93d5bc5021ce342db50f62079daf39aaafb5d311a451846228be49b3"),
    ),
    "voice-android.aar": Source(
        f"https://repo.maven.apache.org/maven2/com/microsoft/onnxruntime/onnxruntime-android/"
        f"{ORT_VERSION}/onnxruntime-android-{ORT_VERSION}.aar",
        Pin(28515295, "04a4617a9c797cf49225595e45b5546081cb34c86ac817581141577d3b7dbfe2"),
    ),
}

# 直接发放的公共资源沿用运行时受信清单中的摘要。
PUBLIC_SOURCES = {
    "model.onnx": "A/kitten_tts_2_pico_en_int4.onnx",
    "dictionary.json": "A/g2p/cmu_misaki_us.json",
    "vocab.json": "A/vocab.json",
}
# 只选取各目标的 CPU 运行库，Linux 读取实际的版本化文件。
RUNTIME_MEMBERS = {
    "windows": ("voice-win.zip", {"windows-x64": f"{ORT_WIN}/lib/onnxruntime.dll"}),
    "linux": ("voice-linux.tgz", {"linux-x64": f"{ORT_LINUX}/lib/libonnxruntime.so.{ORT_VERSION}"}),
    "android": (
        "voice-android.aar",
        {abi: f"jni/{abi}/libonnxruntime.so" for abi in ("arm64-v8a", "armeabi-v7a", "x86_64")},
    ),
}


def fingerprint(path):
    """分块计算文件摘要，以同一格式比较缓存与产物。"""
    sha256 = hashlib.sha256()
    size = 0
    with path.open("rb") as stream:
        for chunk in iter(lambda: stream.read(1 << 20), b""):
            sha256.update(chunk)
            size += len(chunk)
    return Pin(size, sha256.hexdigest())


def require_pin(path, expected):
    """摘要或大小不符时中止，避免发布半成品或使用损坏缓存。"""
    actual = fingerprint(path)
    if actual != expected:
        raise ValueError(f"{path} 校验失败，预期 {expected}，实际 {actual}")


def cached_input(cache, name, source, offline):
    """每次使用前复验缓存，下载验证通过后才原子写入固定文件名。"""
    path = cache / name
    if path.exists():
        require_pin(path, source.pin)
        return path
    if offline:
        raise FileNotFoundError(f"离线缓存缺少 {path}")

    path.parent.mkdir(parents=True, exist_ok=True)
    request = Request(source.url, headers={"User-Agent": "beidanci-speech-pack/1"})
    print(f"下载 {name}", flush=True)
    with tempfile.TemporaryDirectory(prefix=".download-", dir=path.parent) as tmp:
        pending = Path(tmp) / path.name
        with urlopen(request, timeout=60) as response, pending.open("wb") as output:
            remaining = source.pin.bytes + 1
            while remaining:
                chunk = response.read(min(remaining, 1 << 20))
                if not chunk:
                    break
                output.write(chunk)
                remaining -= len(chunk)
        require_pin(pending, source.pin)
        os.replace(pending, path)
    return path


def unpack_member(archive, member, output, transform=None):
    """按固定成员名写入指定目标，不使用归档提供的输出路径。"""
    output.parent.mkdir(parents=True, exist_ok=True)
    if archive.name.endswith(".tgz"):
        with tarfile.open(archive, "r:gz") as package:
            entry = package.getmember(member)
            if not entry.isfile():
                raise ValueError(f"归档成员不是常规文件：{member}")
            with package.extractfile(entry) as stream, output.open("wb") as target:
                shutil.copyfileobj(stream, target)
        return
    with zipfile.ZipFile(archive) as package, package.open(member) as stream, output.open("wb") as target:
        if transform:
            transform(stream)
        shutil.copyfileobj(stream, target)


def skip_eleanor_header(stream):
    """验证 NPY v1 的小端 float32 C 顺序矩阵，只取原始音色张量。"""
    if stream.read(8) != b"\x93NUMPY\x01\x00":
        raise ValueError("Eleanor 音色缺少 NPY v1 头")
    header_size = int.from_bytes(stream.read(2), "little")
    header = ast.literal_eval(stream.read(header_size).decode("ascii").strip())
    if header != {"descr": "<f4", "fortran_order": False, "shape": (510, 256)}:
        raise ValueError("Eleanor 音色张量必须为 510×256 的小端 float32 C 顺序矩阵")


def write_zip(zip_path, root, files):
    """固定成员顺序、时间和权限，以标准 DEFLATE 压缩词典及平台运行库。"""
    with zipfile.ZipFile(zip_path, "w") as archive:
        for path in sorted(files):
            entry = zipfile.ZipInfo(path.relative_to(root).as_posix())
            entry.compress_type = zipfile.ZIP_DEFLATED
            entry.create_system = 3
            entry.external_attr = 0o100644 << 16
            with path.open("rb") as stream, archive.open(entry, "w") as target:
                shutil.copyfileobj(stream, target)


def build_payload(root, platform, version, pins, cache, offline):
    """从运行时清单和原料表构建平台目录，记录每个文件的可复查来源。"""
    pack_id = pins["version"]
    pack = root / ("assets/speech" if platform == "android" else "speech") / pack_id
    pack.mkdir(parents=True)
    sources = dict(ARCHIVE_SOURCES)
    for output, name in PUBLIC_SOURCES.items():
        sources[name] = Source(
            f"{KITTEN_REPO}/resolve/{KITTEN_REV}/{name[2:]}", Pin(**pins["files"][output]),
        )

    # 只有成功验证的原料进入输出清单，同一归档只在本次构建入口校验一次。
    inputs = {}
    files = {}

    def emit(path, name, license_id, member=None, pin=None, transform=None):
        """复制直接资源或按名解包，验证并登记实际交付文件。"""
        if name not in inputs:
            inputs[name] = cached_input(cache, name, sources[name], offline)
        if member:
            unpack_member(inputs[name], member, path, transform=transform)
        else:
            path.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(inputs[name], path)
        actual = fingerprint(path)
        if pin and actual != pin:
            raise ValueError(f"{path.name} 不符合受信运行时清单：{actual}，预期 {pin}")
        record = {**actual._asdict(), "source": name, "license": license_id}
        if member:
            record["member"] = member
        if transform is skip_eleanor_header:
            record["transform"] = "Extract raw little-endian float32 C-order data (510 × 256)"
        files[path.relative_to(root).as_posix()] = record

    for output, name in PUBLIC_SOURCES.items():
        license_id = ["Apache-2.0", "CMUdict"] if output == "dictionary.json" else ["Apache-2.0"]
        emit(pack / output, name, license_id, pin=Pin(**pins["files"][output]))
    emit(pack / "style.bin", VOICES, ["Apache-2.0"], "eleanor.npy", Pin(**pins["files"]["style.bin"]),
         skip_eleanor_header)

    archive, members = RUNTIME_MEMBERS[platform]
    for abi, member in members.items():
        runtime = pins["runtimes"][abi]
        directory = root / "jniLibs" / abi if platform == "android" else pack
        emit(directory / runtime["name"], archive, ["MIT", "ONNX Runtime Third Party Notices"], member,
             Pin(runtime["bytes"], runtime["sha256"]))

    licenses = pack / "licenses"
    emit(licenses / "KittenML-Apache-2.0.txt", APACHE_LICENSE, ["Apache-2.0"])
    emit(licenses / "CMUdict-LICENSE.txt", CMU_LICENSE, ["CMUdict"])
    # Maven AAR 未附许可文本，引用同版本官方 Linux 归档的原始许可和声明。
    ort_license_archive, prefix = (archive, ORT_WIN) if platform == "windows" else ("voice-linux.tgz", ORT_LINUX)
    emit(licenses / "ONNXRuntime-LICENSE.txt", ort_license_archive, ["MIT"], f"{prefix}/LICENSE")
    emit(licenses / "ONNXRuntime-ThirdPartyNotices.txt", ort_license_archive,
         ["ONNX Runtime Third Party Notices"], f"{prefix}/ThirdPartyNotices.txt")

    manifest = {
        "appVersion": version,
        "packVersion": pack_id,
        "platform": platform,
        "kittenRevision": KITTEN_REV,
        "kittenModelCard": f"{KITTEN_REPO}/blob/{KITTEN_REV}/README.md",
        "onnxruntimeVersion": ORT_VERSION,
        "runtimeTargets": list(members),
        "inputs": {name: {"url": sources[name].url, **sources[name].pin._asdict()} for name in inputs},
        "files": files,
    }
    (pack / "manifest.json").write_bytes((json.dumps(manifest, ensure_ascii=False, indent=2, sort_keys=True) + "\n")
                                         .encode("utf-8"))
    return pack


# ZIP 和独立 NSIS 安装器共用这份 Windows PowerShell 维护入口。
WINDOWS_MAINTENANCE = r'''param(
    [Parameter(Mandatory=$true)][string]$Destination,
    [ValidateSet('install', 'rollback', 'uninstall')][string]$Action = 'install'
)

$ErrorActionPreference = 'Stop'
$PackId = '@PACK@'
$Destination = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Destination)
$Speech = Join-Path $Destination 'speech'
$Active = Join-Path $Speech $PackId
$Previous = "$Active.previous"
$Disabled = "$Active.disabled"
$Staging = Join-Path $Speech ".$PackId.install"
$Candidate = Join-Path $Staging 'candidate'
$Old = Join-Path $Staging 'old'

# 直接使用 .NET，兼容由安装器启动且未加载 PowerShell 管理模块的环境。
function Get-Sha256([string]$Path) {
    $hash = [Security.Cryptography.SHA256]::Create()
    try {
        $stream = [IO.File]::OpenRead($Path)
        try { [BitConverter]::ToString($hash.ComputeHash($stream)).Replace('-', '') }
        finally { $stream.Dispose() }
    } finally {
        $hash.Dispose()
    }
}

# 按发布清单验证已复制的文件，且只接受语音包内的固定目录。
function Get-VerifiedManifest([string]$Directory) {
    $manifest = Join-Path $Directory 'manifest.json'
    $record = Get-Content -LiteralPath $manifest -Raw -Encoding UTF8 | ConvertFrom-Json
    $allowed = '^' + [regex]::Escape("speech/$PackId/") + '(?:licenses/)?[A-Za-z0-9][A-Za-z0-9._-]*$'
    if ($record.packVersion -cne $PackId -or $record.platform -cne 'windows' -or
        @($record.files.PSObject.Properties).Count -ne 9) {
        throw "语音包清单的版本、平台或文件数量无效：$manifest"
    }
    foreach ($entry in $record.files.PSObject.Properties) {
        if ($entry.Name -cnotmatch $allowed) { throw "清单含无效路径：$($entry.Name)" }
        $file = Join-Path $Directory $entry.Name.Substring("speech/$PackId/".Length)
        $info = Get-Item -LiteralPath $file
        if ($info.PSIsContainer -or $info.Length -ne $entry.Value.bytes -or
            (Get-Sha256 $file) -ne $entry.Value.sha256) {
            throw "语音包文件校验失败：$file"
        }
    }
    Get-Sha256 $manifest
}

# 中断时优先恢复活动目录；已切换时只将校验通过的旧包保留为备份。
function Complete-Switch {
    if (Test-Path -LiteralPath $Old -PathType Container) {
        if (!(Test-Path -LiteralPath $Active)) {
            [IO.Directory]::Move($Old, $Active)
        } else {
            $valid = $true
            try { Get-VerifiedManifest $Old | Out-Null } catch { $valid = $false }
            if ($valid) {
                if (Test-Path -LiteralPath $Previous) { Remove-Item -LiteralPath $Previous -Recurse -Force }
                [IO.Directory]::Move($Old, $Previous)
            }
        }
    }
    if (Test-Path -LiteralPath $Staging) { Remove-Item -LiteralPath $Staging -Recurse -Force }
}

# 锁住同一个目标目录的维护操作。它随进程退出释放，重试时可恢复两次重命名之间的中断。
[IO.Directory]::CreateDirectory($Speech) | Out-Null
$lock = [IO.File]::Open((Join-Path $Speech ".$PackId.lock"), 'OpenOrCreate', 'Write', 'None')
try {
    Complete-Switch
    if ($Action -eq 'uninstall') {
        if (Test-Path -LiteralPath $Active) {
            if (Test-Path -LiteralPath $Disabled) { throw "请先移走旧的停用备份：$Disabled" }
            [IO.Directory]::Move($Active, $Disabled)
        }
        return
    }

    $source = Join-Path $PSScriptRoot "speech/$PackId"
    if ($Action -eq 'rollback') { $source = $Previous }
    $expected = Get-VerifiedManifest $source
    $current = $null
    if (Test-Path -LiteralPath $Active) {
        try { $current = Get-VerifiedManifest $Active } catch { $current = $null }
    }
    if ($current -eq $expected) { return }

    [IO.Directory]::CreateDirectory($Staging) | Out-Null
    try {
        Copy-Item -LiteralPath $source -Destination $Candidate -Recurse
        if ((Get-VerifiedManifest $Candidate) -ne $expected) { throw '暂存清单在复制时发生变化' }
        if (Test-Path -LiteralPath $Active) { [IO.Directory]::Move($Active, $Old) }
        [IO.Directory]::Move($Candidate, $Active)
    } finally {
        Complete-Switch
    }
} finally {
    $lock.Dispose()
}
'''

# NSIS 作为可选独立组件，主程序现有的完整和精简安装包继续独立发布。
WINDOWS_NSIS = r'''Unicode true
!include "MUI2.nsh"
!include "Sections.nsh"

Name "拾词 Pico 离线语音包"
OutFile "beidanci-pico-windows-setup.exe"
InstallDir "$LOCALAPPDATA\app.beidanci.desktop"
RequestExecutionLevel user
SetCompressor /SOLID lzma
; 固定内容构建不携带暂存文件的本次写入时间。
SetDateSave off
ShowInstDetails show

Var MaintenanceAction
Var SelectedSection

!insertmacro MUI_PAGE_COMPONENTS
!define MUI_DIRECTORYPAGE_TEXT_TOP "请完全退出拾词。可使用默认的用户数据目录，或选择拾词程序所在目录。"
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_LANGUAGE "SimpChinese"
!insertmacro MUI_LANGUAGE "English"

; 三个界面选项与 ZIP 调用同一个维护入口，只在安装时解出语音数据。
Section "安装或修复语音包" InstallSpeech
  InitPluginsDir
  SetOutPath "$PLUGINSDIR\speech\@PACK@"
  File /r "speech\@PACK@\*.*"
  StrCpy $MaintenanceAction "install"
  Call MaintainSpeech
SectionEnd

Section /o "回退到备份" RollbackSpeech
  StrCpy $MaintenanceAction "rollback"
  Call MaintainSpeech
SectionEnd

Section /o "停用语音包" DisableSpeech
  StrCpy $MaintenanceAction "uninstall"
  Call MaintainSpeech
SectionEnd

; 一次只执行一个维护动作，静默模式默认安装。
Function .onInit
  StrCpy $SelectedSection ${InstallSpeech}
FunctionEnd

Function .onSelChange
  !insertmacro StartRadioButtons $SelectedSection
  !insertmacro RadioButton ${InstallSpeech}
  !insertmacro RadioButton ${RollbackSpeech}
  !insertmacro RadioButton ${DisableSpeech}
  !insertmacro EndRadioButtons
FunctionEnd

; 将退出码传给安装器和静默安装调用者。
Function MaintainSpeech
  InitPluginsDir
  SetOutPath "$PLUGINSDIR"
  File "install-speech.ps1"
  nsExec::ExecToLog '"$SYSDIR\WindowsPowerShell\v1.0\powershell.exe" -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "$PLUGINSDIR\install-speech.ps1" -Destination "$INSTDIR\." -Action $MaintenanceAction'
  Pop $0
  ${If} $0 != "0"
    SetErrorLevel 1
    Abort "无法维护 Pico 语音包。请查看详细信息，然后重试。"
  ${EndIf}
FunctionEnd
'''


def write_desktop_bundle(root, pack, platform, makensis):
    """生成可直接解压的 ZIP 和平台对应的离线维护资源。"""
    pack_id = pack.name
    instructions = root / "INSTALL.txt"
    steps = f"""拾词 Pico 离线语音包（{platform} x64）

1. 完全退出拾词。将 ZIP 解压到临时目录。
2. 将 speech/{pack_id} 复制到拾词程序同级或拾词数据目录的 speech 下。
   已有语音包时，先复制为 speech/{pack_id}.new，再按照新包 manifest.json 核对文件大小及 SHA-256。
   如已有 {pack_id}.previous，先将它移到另一个备份位置。
   将旧目录改名为 {pack_id}.previous，然后将 {pack_id}.new 改名为 {pack_id}。
3. 启动拾词并选择本地语音。回退时先退出拾词，移走活动目录，再将备份改回 {pack_id}。
   要停用，退出拾词后将活动目录改名为 {pack_id}.disabled。
"""
    files = [path for path in pack.rglob("*") if path.is_file()]
    if platform == "windows":
        script = root / "install-speech.ps1"
        script.write_bytes(WINDOWS_MAINTENANCE.replace("@PACK@", pack_id).encode("utf-8-sig"))
        files.append(script)
        steps += """
Windows 也可运行独立的 Pico 组件 EXE，选择安装、回退或停用。
ZIP 的等价操作在解压目录中运行以下命令。目标为程序同级目录或拾词数据目录。
  powershell -NoProfile -ExecutionPolicy Bypass -File .\\install-speech.ps1 -Destination "D:\\拾词" -Action install
  将 install 改成 rollback 或 uninstall 可回退或停用。

缺少原生运行依赖时，可在有网机器从 Microsoft 准备 x64 Visual C++ Redistributable
的独立安装介质，带到目标机器离线安装。主程序同时需要 WebView2 Runtime。
  https://learn.microsoft.com/en-us/cpp/windows/latest-supported-vc-redist
  https://developer.microsoft.com/en-us/microsoft-edge/webview2/#download-section
"""
        nsi = root / "pico-component.nsi"
        nsi.write_bytes(WINDOWS_NSIS.replace("@PACK@", pack_id).encode("utf-8-sig"))
        if makensis:
            subprocess.run([str(makensis), "/V2" if os.name == "nt" else "-V2", nsi.name], cwd=root, check=True)
    instructions.write_bytes(steps.encode("utf-8"))
    files.append(instructions)
    write_zip(root / f"beidanci-pico-{platform}.zip", root, files)


@contextmanager
def publish_lock(path):
    """同平台并发构建只串行切换目录，操作系统在进程中断时释放锁。"""
    with path.open("a+b") as stream:
        if os.name == "nt":
            import msvcrt

            stream.seek(0)
            msvcrt.locking(stream.fileno(), msvcrt.LK_LOCK, 1)
        else:
            import fcntl

            fcntl.flock(stream.fileno(), fcntl.LOCK_EX)
        yield


def publish(staged, target):
    """构建完成才切换平台目录，切换失败时恢复上次完整产物。"""
    backup = target.with_name(f".{target.name}.previous")
    with publish_lock(target.with_name(f".{target.name}.lock")):
        if backup.exists():
            if target.exists():
                shutil.rmtree(backup)
            else:
                backup.rename(target)
        if target.exists():
            target.rename(backup)
        try:
            staged.rename(target)
        except BaseException:
            if backup.exists():
                backup.rename(target)
            raise
        if backup.exists():
            shutil.rmtree(backup)


def main():
    """解析平台与缓存位置，并将验证完成的语音包发布到版本目录。"""
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("platform", choices=RUNTIME_MEMBERS, help="目标平台")
    parser.add_argument("--cache", type=Path, default=ROOT / "release/.speech-cache",
                        help="缓存绝对路径，使用 A/ 和 voice-* 文件名")
    parser.add_argument("--offline", action="store_true", help="只使用现有缓存，禁止下载")
    parser.add_argument("--makensis", type=Path, help="可选的 NSIS 编译器绝对路径，仅用于 Windows 组件")
    parser.add_argument("--bundle-dir", type=Path, help="仅向指定的空构建目录输出应用内置资源")
    args = parser.parse_args()
    if not args.cache.is_absolute():
        parser.error("--cache 必须为绝对路径")
    if args.makensis and (args.platform != "windows" or not args.makensis.is_absolute()):
        parser.error("--makensis 仅用于 Windows 组件，必须为绝对路径")
    if args.bundle_dir and (not args.bundle_dir.is_absolute() or args.makensis):
        parser.error("--bundle-dir 必须为绝对路径，且不能与 --makensis 同时使用")

    try:
        config = json.loads((ROOT / "src-tauri/tauri.conf.json").read_text(encoding="utf-8"))
        version = config["version"]
        pins = json.loads((ROOT / "src-tauri/src/speech/local/pico.json").read_text(encoding="utf-8"))
        if not re.fullmatch(r"[0-9][0-9A-Za-z.+-]*", version) or not re.fullmatch(r"pico-[0-9A-Za-z-]+", pins["version"]):
            raise ValueError("无效的应用版本或语音包标识")
        if args.bundle_dir:
            if not args.bundle_dir.is_dir() or any(args.bundle_dir.iterdir()):
                raise ValueError("内置资源输出目录必须已存在且为空")
            build_payload(args.bundle_dir, args.platform, version, pins, args.cache, args.offline)
            print(f"已生成应用内置语音资源 {args.bundle_dir}")
            return 0
        output = ROOT / "release" / version / f"speech-{args.platform}"
        output.parent.mkdir(parents=True, exist_ok=True)
        with tempfile.TemporaryDirectory(prefix=f".{output.name}.staging-", dir=output.parent) as temp:
            staged = Path(temp) / output.name
            pack = build_payload(staged, args.platform, version, pins, args.cache, args.offline)
            if args.platform != "android":
                write_desktop_bundle(staged, pack, args.platform, args.makensis)
            publish(staged, output)
    except (KeyError, OSError, ValueError, tarfile.TarError, zipfile.BadZipFile, subprocess.SubprocessError) as error:
        print(f"语音包构建失败：{error}", file=sys.stderr)
        return 1
    print(f"已生成 {output}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
