import { execFileSync } from 'node:child_process'
import { copyFileSync, existsSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs'
import { zipSync } from 'fflate'

/** 两个版本共用 Cargo 输出目录，每次构建结束立即归档后再开始下一版。 */
const editions = process.argv.length === 2 ? ['full', 'lite'] : process.argv.slice(2)
if (process.platform !== 'win32' || process.arch !== 'x64') throw new Error('请在 Windows x64 下打包')
/** 版本号同时用于发布目录和 Tauri 默认生成的 NSIS 文件名。 */
const { productName, version } = JSON.parse(readFileSync('src-tauri/tauri.conf.json', 'utf8'))
/** 保持独立程序文件名，兼容 Winc 插件的路径校验。 */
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

  /** 外层文件名区分版本，压缩包内保留可执行程序原名。 */
  const prefix = destination + '/beidanci-' + edition + '-x64'
  const installer = output + '/bundle/nsis/' + productName + '_' + version + '_x64-setup.exe'
  copyFileSync(installer, prefix + '-setup.exe')
  writeFileSync(prefix + '-portable.zip', zipSync({
    'beidanci.exe': readFileSync(output + '/beidanci.exe'),
    'LICENSE.txt': readFileSync('LICENSE'),
  }))
  console.log('已生成 ' + prefix + '-setup.exe 和独立运行包')
}
