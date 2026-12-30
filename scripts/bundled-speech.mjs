import { execFileSync } from 'node:child_process'
import { mkdirSync, mkdtempSync, rmSync } from 'node:fs'
import { join, resolve } from 'node:path'

/** 为单次发布构建准备经固定摘要验证的资源，独立组件和既有发布物仍可复验。 */
export function prepareBundledSpeech(platform) {
  const staging = resolve('.audit')
  mkdirSync(staging, { recursive: true })
  /** mkdtemp 只在指定的构建目录下创建本次独占的资源目录。 */
  const directory = mkdtempSync(join(staging, 'bundled-speech-'))
  /** 只清理本次创建的目录，避免改动其他构建或历史包。 */
  const cleanup = () => rmSync(directory, { recursive: true, force: true })
  try {
    const args = ['scripts/speech-pack.py', platform, '--bundle-dir', directory]
    if (process.env.BEIDANCI_SPEECH_OFFLINE === '1') args.push('--offline')
    execFileSync(process.platform === 'win32' ? 'python' : 'python3', args, { stdio: 'inherit' })
    return { directory, cleanup }
  } catch (error) {
    cleanup()
    throw error
  }
}
