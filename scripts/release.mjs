import { execFileSync } from 'node:child_process'
import { copyFileSync, existsSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs'
import { zipSync } from 'fflate'

/** 两个版本共用 Cargo 输出目录，每次构建结束立即归档后再开始下一版。 */
const editions = process.argv.length === 2 ? ['full', 'lite'] : process.argv.slice(2)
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
/** 隔离历史发布物，避免发布时覆盖旧版本。 */
const destination = 'release/' + version
mkdirSync(destination, { recursive: true })

for (const edition of editions) {
  if (!['full', 'lite'].includes(edition)) throw new Error('不支持的发布版本：' + edition)
  console.log('正在构建 ' + edition)
  execFileSync(process.execPath, ['node_modules/@tauri-apps/cli/tauri.js', 'build'], {
    stdio: 'inherit',
    env: { ...process.env, BEIDANCI_EDITION: edition },
  })
  if (existsSync('dist/books') !== (edition === 'full')) throw new Error('构建的词库与所选版本不符')

  /** 发布物文件名区分完整版和精简版。 */
  const prefix = destination + '/beidanci-' + edition + '-x64'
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
  }))
  console.log('已生成 ' + prefix + '-setup.exe 和独立运行包')
}
