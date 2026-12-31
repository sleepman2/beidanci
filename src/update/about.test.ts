import { invoke } from '@tauri-apps/api/core'
import { createPinia } from 'pinia'
import { createSSRApp } from 'vue'
import { renderToString } from 'vue/server-renderer'
import { expect, it, vi } from 'vitest'
import About from '../settings/About.vue'
import { useUpdate, type UpdateInfo } from './index'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }))

it('关于页重新进入时展示检查进度和已忽略新版的真实链接', async () => {
  /** 由多次进入关于页共用的应用状态。 */
  const pinia = createPinia()
  /** 模拟每次重新进入时创建新的关于页实例。 */
  function renderAbout() {
    return renderToString(createSSRApp(About).use(pinia))
  }
  /** 控制在用户离开页面后才收到更新结果。 */
  let finishCheck!: (info: UpdateInfo) => void
  vi.mocked(invoke).mockReturnValueOnce(new Promise<UpdateInfo>(resolve => { finishCheck = resolve }))

  /** 首次进入的页面内容。 */
  const idle = await renderAbout()
  expect(idle).toContain('拾词')
  expect(idle).toContain('icon.png')
  expect(idle).not.toContain('disabled')

  /** 首次点击检查发起的请求，离开页面后仍在运行。 */
  const check = useUpdate(pinia).checkManually()
  /** 再次进入时的在途进度。 */
  const checking = await renderAbout()
  expect(checking).toContain('type="button" disabled')
  expect(checking).toContain('role="status"')
  expect(checking).toContain('正在检查更新…')

  finishCheck({
    tag: 'v0.3.0',
    version: '0.3.0',
    ignored: true,
    url: 'https://github.com/sleepman2/beidanci/releases/tag/v0.3.0',
  })
  await check

  /** 请求完成后重新进入的页面内容。 */
  const available = await renderAbout()
  expect(available).toContain('发现新版本 v0.3.0')
  expect(available).toContain('href="https://github.com/sleepman2/beidanci/releases/tag/v0.3.0"')
  expect(available).toContain('target="_blank"')
  expect(available).not.toContain('disabled')
  expect(invoke).toHaveBeenCalledExactlyOnceWith('update_check')
})
