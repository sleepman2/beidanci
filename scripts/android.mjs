import { execFileSync } from 'node:child_process'
import { copyFileSync, existsSync, mkdirSync, readFileSync, readdirSync, rmSync } from 'node:fs'
import { delimiter, join, resolve } from 'node:path'
import { prepareBundledSpeech } from './bundled-speech.mjs'

/** 在子进程内设置 SDK 和工具链，桌面构建仍使用开发机原来的环境。 */
const env = { ...process.env, BEIDANCI_EDITION: 'full', TAURI_ENV_PLATFORM: 'android' }
// Windows 会把 Path 和 PATH 视为同一键，复制到普通对象后需使用原键名。
const pathKey = Object.keys(env).find(key => key.toUpperCase() === 'PATH') || 'PATH'
/** Windows 开发环境约定的安装位置，其他机器可以通过环境变量指定。 */
const tools = 'D:/Develop/tools/Android'
env.ANDROID_HOME ||= env.ANDROID_SDK_ROOT || join(tools, 'Sdk')
env.NDK_HOME ||= join(env.ANDROID_HOME, 'ndk', '28.2.13676358')
if (process.platform === 'win32' && existsSync(join(tools, 'Gradle'))) {
  env.GRADLE_USER_HOME ||= join(tools, 'Gradle')
}
if (!existsSync(join(env.NDK_HOME, 'source.properties'))) {
  throw new Error('请安装 Android NDK 或设置 NDK_HOME。')
}
/** 独立的 rustup 与 vfox 共用 Cargo 下载缓存。 */
const rustBin = join(tools, 'Rust', 'cargo', 'bin')
if (process.platform === 'win32' && !env.RUSTUP_HOME && existsSync(join(rustBin, 'rustup.exe'))) {
  env.RUSTUP_HOME = join(tools, 'Rust', 'rustup')
  env[pathKey] = rustBin + delimiter + env[pathKey]
}
env[pathKey] = join(env.ANDROID_HOME, 'platform-tools') + delimiter + env[pathKey]

/** Windows 主机使用 NDK 构建的静态库，架构各自独立，避免影响 Windows 的系统 TLS。 */
const targets = ['aarch64-linux-android', 'armv7-linux-androideabi', 'x86_64-linux-android']
for (const target of targets) {
  /** openssl-sys 按目标三元组查找库和头文件。 */
  const prefix = target.toUpperCase().replaceAll('-', '_') + '_OPENSSL_'
  /** 允许开发机用已有工具链覆盖默认目录。 */
  const dir = join(env.BEIDANCI_OPENSSL_ROOT || join(tools, 'openssl', '4.1.0-android'), target)
  if (!existsSync(join(dir, 'libssl.a')) || env[prefix + 'DIR']) continue
  env[prefix + 'NO_VENDOR'] = '1'
  env[prefix + 'STATIC'] = '1'
  env[prefix + 'LIB_DIR'] = dir
  env[prefix + 'INCLUDE_DIR'] = join(dir, 'include')
}

/** 调试 APK 一并包含手机和模拟器的架构，安装后可离线打开词库。 */
const action = process.argv[2]
if (!['dev', 'build'].includes(action)) throw new Error('请选择 dev 或 build。')
/** 使用 Tauri 发布版本定位默认 APK 输出目录。 */
const { version } = JSON.parse(readFileSync('src-tauri/tauri.conf.json', 'utf8'))
/** 直接使用仓库锁定的 CLI，避免调用系统安装的其他 Tauri 版本。 */
const args = ['node_modules/@tauri-apps/cli/tauri.js', 'android', action]
/** 从 Gradle 的通用调试 APK 输出目录归档本次构建。 */
const output = 'src-tauri/gen/android/app/build/outputs/apk/universal/debug'
/** 标准构建随包携带离线语音，开发时按需准备。 */
const bundledSpeech = action === 'build' || process.argv.includes('--speech')
  ? prepareBundledSpeech('android')
  : undefined
try {
  if (bundledSpeech) {
    env.BEIDANCI_SPEECH_DIR = resolve(bundledSpeech.directory)
  } else {
    delete env.BEIDANCI_SPEECH_DIR
  }

  if (action === 'build') {
    // 切换语音资源时，增量更新 ZIP 会留下数十 MiB 空洞。仅重建这一个生成的 APK。
    rmSync(join(output, 'app-universal-debug.apk'), { force: true })
    args.push('--debug', '--apk', '--target', 'aarch64', 'armv7', 'x86_64')
  }
  execFileSync(process.execPath, [...args, ...process.argv.slice(3).filter(arg => arg !== '--speech')], { env, stdio: 'inherit' })

  if (action === 'build') {
    /** 仅选择 Gradle 本次通用调试构建记录的 APK。 */
    const metadata = JSON.parse(readFileSync(join(output, 'output-metadata.json'), 'utf8'))
    /** 完整构建必须包含全部离线词本。 */
    const books = readdirSync('dist/books').filter(file => file.endsWith('.json'))
    if (books.length !== 81 || metadata.elements.length !== 1) throw new Error('请检查完整版词库及 APK 产物。')
    /** 默认按版本归档，发布流程可指定独立的候选产物目录。 */
    const destination = env.BEIDANCI_RELEASE_DIR || join('release', version)
    mkdirSync(destination, { recursive: true })
    /** 保持固定的产物名称，方便 adb 安装复测。 */
    const apk = join(destination, 'beidanci-full-android-debug.apk')
    copyFileSync(join(output, metadata.elements[0].outputFile), apk)
    console.log('已生成', apk)
  }
} finally {
  bundledSpeech?.cleanup()
}
