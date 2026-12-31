import { invoke } from '@tauri-apps/api/core'
import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { useUpdate, type UpdateInfo } from './index'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }))

/** 后端确认有更新时返回的版本信息。 */
const available: UpdateInfo = {
  tag: 'v0.2.8',
  version: '0.2.8',
  url: 'https://github.com/sleepman2/beidanci/releases/tag/v0.2.8',
  ignored: false,
}

describe('更新提示', () => {
  beforeEach(() => {
    setActivePinia(createPinia())
    vi.resetAllMocks()
  })

  it('检查到新版本时记录版本并显示提示条', async () => {
    vi.mocked(invoke).mockResolvedValueOnce(available)
    const update = useUpdate()
    await update.check()
    expect(update.info).toEqual(available)
    expect(update.visible).toBe(true)
    expect(invoke).toHaveBeenCalledExactlyOnceWith('update_check')
  })

  it('启动检查对已忽略的新版保持安静', async () => {
    vi.mocked(invoke).mockResolvedValueOnce({ ...available, ignored: true })
    /** 当前用例共用的启动和手动检查状态。 */
    const update = useUpdate()
    await update.check()
    expect(update.visible).toBe(false)
  })

  it('没有更新时保持隐藏', async () => {
    vi.mocked(invoke).mockResolvedValueOnce(null)
    const update = useUpdate()
    await update.check()
    expect(update.info).toBeNull()
    expect(update.visible).toBe(false)
    expect(update.manual).toEqual({ status: 'idle' })
  })

  it('检查抛错时静默放弃，不显示错误也不显示提示条', async () => {
    vi.mocked(invoke).mockRejectedValueOnce('网络不可达')
    const update = useUpdate()
    await expect(update.check()).resolves.toBeUndefined()
    expect(update.info).toBeNull()
    expect(update.visible).toBe(false)
    expect(update.manual).toEqual({ status: 'idle' })
  })

  it('启动与关于页共用在途请求，手动检查仍显示已忽略的版本', async () => {
    /** 后端已记录忽略，但关于页仍需展示的新版本。 */
    const ignored = { ...available, ignored: true }
    vi.mocked(invoke).mockResolvedValueOnce(ignored)
    /** 当前用例共用的启动和手动检查状态。 */
    const update = useUpdate()

    expect(update.manual).toEqual({ status: 'idle' })
    // 启动检查先发出，关于页加入同一个尚未完成的请求。
    /** 启动检查的完成信号。 */
    const startup = update.check()
    /** 用户第一次点击检查的完成信号。 */
    const manual = update.checkManually()
    expect(useUpdate().manual).toEqual({ status: 'checking' })
    await Promise.all([startup, manual, update.checkManually()])

    expect(invoke).toHaveBeenCalledExactlyOnceWith('update_check')
    expect(useUpdate().manual).toEqual({ status: 'available', info: ignored })
    expect(update.visible).toBe(false)
  })

  it('手动检查发现新版时不会单独显示启动提示条', async () => {
    vi.mocked(invoke).mockResolvedValueOnce(available)
    /** 当前用例共用的启动和手动检查状态。 */
    const update = useUpdate()

    await update.checkManually()

    expect(update.manual).toEqual({ status: 'available', info: available })
    expect(update.visible).toBe(false)
  })

  it('关闭启动提示后仍能手动查看新版', async () => {
    vi.mocked(invoke).mockResolvedValue(available)
    /** 当前用例共用的启动和手动检查状态。 */
    const update = useUpdate()
    await update.check()
    update.dismiss()

    await update.checkManually()

    expect(update.manual).toEqual({ status: 'available', info: available })
    expect(update.visible).toBe(false)
    expect(invoke).toHaveBeenCalledTimes(2)
  })

  it('启动和手动检查共用一次失败，关于页重试后可显示已是最新版', async () => {
    vi.mocked(invoke).mockRejectedValueOnce('invalid_release').mockResolvedValueOnce(null)
    /** 当前用例共用的启动和手动检查状态。 */
    const update = useUpdate()

    await Promise.all([update.checkManually(), update.check()])
    expect(update.manual).toEqual({ status: 'error' })
    expect(update.visible).toBe(false)
    expect(invoke).toHaveBeenCalledExactlyOnceWith('update_check')

    await update.checkManually()
    expect(update.manual).toEqual({ status: 'current' })
    expect(update.visible).toBe(false)
    expect(invoke).toHaveBeenCalledTimes(2)
  })

  it('点关闭只隐藏本次会话的提示，不清空已发现的版本', async () => {
    vi.mocked(invoke).mockResolvedValueOnce(available)
    const update = useUpdate()
    await update.check()
    update.dismiss()
    expect(update.visible).toBe(false)
    expect(update.info).toEqual(available)
    expect(invoke).toHaveBeenCalledTimes(1)
  })

  it('忽略此版本会按归一化版本号写入后端并隐藏提示', async () => {
    vi.mocked(invoke)
      .mockResolvedValueOnce(available)
      .mockResolvedValueOnce(undefined)
    const update = useUpdate()
    await update.check()
    await update.ignore()
    expect(invoke).toHaveBeenNthCalledWith(2, 'update_ignore', { version: '0.2.8' })
    expect(update.visible).toBe(false)
  })

  it('忽略写入失败时不抛出，提示条保持可见以便重试', async () => {
    vi.mocked(invoke)
      .mockResolvedValueOnce(available)
      .mockRejectedValueOnce('数据库不可用')
    const update = useUpdate()
    await update.check()
    await expect(update.ignore()).resolves.toBeUndefined()
    expect(update.visible).toBe(true)
  })
})
