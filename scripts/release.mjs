import { execFileSync } from 'node:child_process'
import { copyFileSync, existsSync, mkdirSync, readFileSync, readdirSync, statSync, writeFileSync } from 'node:fs'
import { join, relative, resolve } from 'node:path'
import { zipSync } from 'fflate'
import { prepareBundledSpeech } from './bundled-speech.mjs'

/** 两个版本共用 Cargo 输出目录，每次构建结束立即归档后再开始下一版。 */
const editions = process.argv.slice(2).filter(arg => arg !== '--speech')
if (!editions.length) editions.push('full', 'lite')
/** Linux x64 归档 Debian 安装包，Windows x64 归档 NSIS 和独立运行包。 */
const linux = process.platform === 'linux'
if ((!linux && process.platform !== 'win32') || process.arch !== 'x64') throw new Error('请在 Windows x64 或 Linux x64 下打包')
/** 主配置的版本号同时用于发布目录和 Tauri 默认生成的安装包文件名。 */
const { productName: defaultProductName, version } = JSON.parse(readFileSync('src-tauri/tauri.conf.json', 'utf8'))
/** Tauri 在 Linux 使用平台配置中的 Debian 包名。 */
const productName = linux
  ? JSON.parse(readFileSync('src-tauri/tauri.linux.conf.json', 'utf8')).productName
  : defaultProductName
/** Tauri 默认将两种桌面平台的产物写入此目录。 */
const output = 'src-tauri/target/release'
/** 候选构建可单独归档，常规发布目录沿用原有约定。 */
const destination = resolve(process.env.BEIDANCI_RELEASE_DIR || join('release', version))
if (editions.some(edition => !['full', 'lite'].includes(edition))) throw new Error('请选择 full 或 lite')
mkdirSync(destination, { recursive: true })

/** 取自 VS 的 x64 可再发行目录，随包补齐 ONNX Runtime 的应用本地依赖。 */
function windowsRuntime() {
  const vswhere = join(process.env['ProgramFiles(x86)'] || 'C:/Program Files (x86)',
    'Microsoft Visual Studio', 'Installer', 'vswhere.exe')
  let redist = process.env.VCToolsRedistDir
  if (!redist && existsSync(vswhere)) {
    const install = execFileSync(vswhere, ['-latest', '-products', '*', '-requires',
      'Microsoft.VisualStudio.Component.VC.Tools.x86.x64', '-property', 'installationPath'],
    { encoding: 'utf8' }).trim()
    if (install) {
      const defaultVersion = join(install, 'VC/Auxiliary/Build/Microsoft.VCRedistVersion.default.txt')
      if (existsSync(defaultVersion)) {
        redist = join(install, 'VC/Redist/MSVC', readFileSync(defaultVersion, 'utf8').trim())
      }
    }
  }
  const x64 = redist && join(redist, 'x64')
  const crt = x64 && existsSync(x64) && readdirSync(x64, { withFileTypes: true })
    .find(entry => entry.isDirectory() && /^Microsoft\.VC\d+\.CRT$/i.test(entry.name))
  if (!crt) throw new Error('未找到 Visual C++ x64 可再发行 DLL，请安装 MSVC x64 构建工具或设置 VCToolsRedistDir')
  return ['msvcp140.dll', 'msvcp140_1.dll', 'vcruntime140.dll', 'vcruntime140_1.dll'].map(name => {
    const source = join(x64, crt.name, name)
    if (!existsSync(source) || !statSync(source).isFile()) throw new Error('缺少 Visual C++ 运行库 ' + name)
    return { source, name }
  })
}

/** 两个版本共用这份已校验的发布资源，构建完成后清理临时目录。 */
const { directory, cleanup } = prepareBundledSpeech(linux ? 'linux' : 'windows')
try {
  const speech = join(directory, 'speech')
  /** 打包输入只含当前平台的一套语音资源。 */
  const [pack] = readdirSync(speech, { withFileTypes: true })
  if (!pack?.isDirectory()) throw new Error('未找到已校验的内置语音资源')
  const packDirectory = join(speech, pack.name)
  /** 安装包和便携版采用相同路径，区别于旧版手动安装的组件。 */
  const resourcePath = 'bundled-speech/' + pack.name
  const files = readdirSync(packDirectory, { recursive: true, withFileTypes: true })
    .filter(file => file.isFile())
    .map(file => {
      const source = join(file.parentPath, file.name)
      return { source, name: resourcePath + '/' + relative(packDirectory, source).replaceAll('\\', '/') }
    })
  if (!linux) files.push(...windowsRuntime())
  /** 将同一组文件交给 Tauri 和便携 ZIP，保证路径及内容一致。 */
  const config = join(directory, 'tauri.bundle.json')
  writeFileSync(config, JSON.stringify({
    bundle: { resources: Object.fromEntries(files.map(({ source, name }) => [source.replaceAll('\\', '/'), name])) },
  }))

  for (const edition of editions) {
    console.log('正在构建 ' + edition)
    execFileSync(process.execPath, ['node_modules/@tauri-apps/cli/tauri.js', 'build', '--config', config], {
      stdio: 'inherit',
      env: { ...process.env, BEIDANCI_EDITION: edition },
    })
    if (existsSync('dist/books') !== (edition === 'full')) throw new Error('构建的词库与所选版本不符')

    /** 发布物文件名区分完整版和精简版。 */
    const prefix = join(destination, 'beidanci-' + edition + '-x64')
    if (linux) {
      /** Debian 产物使用 amd64，发布文件名沿用 x64。 */
      const deb = output + '/bundle/deb/' + productName + '_' + version + '_amd64.deb'
      copyFileSync(deb, prefix + '.deb')
      console.log('已生成 ' + prefix + '.deb')
      continue
    }

    /** Windows 安装包沿用 Tauri 的 NSIS 命名规则。 */
    const installer = output + '/bundle/nsis/' + productName + '_' + version + '_x64-setup.exe'
    copyFileSync(installer, prefix + '-setup.exe')
    // Winc 插件按原名查找独立运行包中的可执行程序。
    writeFileSync(prefix + '-portable.zip', zipSync({
      'beidanci.exe': readFileSync(output + '/beidanci.exe'),
      'LICENSE.txt': readFileSync('LICENSE'),
      ...Object.fromEntries(files.map(({ source, name }) => [name, readFileSync(source)])),
    }))
    console.log('已生成 ' + prefix + '-setup.exe 和独立运行包')
  }
} finally {
  cleanup()
}
