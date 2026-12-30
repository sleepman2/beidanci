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

  it('没有更新时保持隐藏', async () => {
    vi.mocked(invoke).mockResolvedValueOnce(null)
    const update = useUpdate()
    await update.check()
    expect(update.info).toBeNull()
    expect(update.visible).toBe(false)
  })

  it('检查抛错时静默放弃，不显示错误也不显示提示条', async () => {
    vi.mocked(invoke).mockRejectedValueOnce('网络不可达')
    const update = useUpdate()
    await expect(update.check()).resolves.toBeUndefined()
    expect(update.info).toBeNull()
    expect(update.visible).toBe(false)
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
