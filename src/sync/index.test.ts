import { setActivePinia, createPinia } from 'pinia'
import { beforeEach, afterEach, it, expect, vi } from 'vitest'
import { invoke } from '@tauri-apps/api/core'
import { useLibrary } from '../store'
import { useSync } from './index'
import type { Session } from '../model'
import type { Snapshot } from './merge'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }))

/** 两台设备都没有任务时也应能建立首次同步基线。 */
const empty: Snapshot = { tasks: [], mastered: [], active: null }
/** 记录真实状态管理发出的命令，云端响应按场景提供。 */
const ipc = vi.mocked(invoke)
/** 启动和托盘事件共用同一份测试配置。 */
const config = { startup: true, exit: true, hide: true, show: true }
/** 旧目标及其独立的恢复点。 */
const statusA = {
  configured: true, hasSecret: true, pending: 1, lastSync: null,
  config: { ...config, kind: 'webdav' as const, endpoint: 'https://a.example.test', username: 'account',
    path: 'beidanci', branch: 'main', region: 'us-east-1', repo: '', bucket: '', userAgent: '' },
  history: [{ id: '12345678-old-target', at: 1 }],
}
/** 新目标不可复用旧目标的历史，即使恢复点 ID 前缀相同。 */
const statusB = {
  ...statusA,
  config: { ...statusA.config, endpoint: 'https://b.example.test' },
  history: [{ id: '12345678-new-target', at: 2 }],
}
/** 每次读取都分配不同的提交标识，便于发现过期重试。 */
let request = 0

/** 使用真实 Pinia 写入和同步路径，模拟只替代桌面 IPC。 */
async function respond(command: string): Promise<unknown> {
  if (command === 'sync_status') return { configured: true, config, pending: 1, history: [] }
  if (command === 'sync_prepare') return { local: empty, remote: null, base: null, token: String(++request) }
  if (command === 'sync_finish') return false
  if (command === 'save_step') return 2
}

/** 统计在途同步是否被多个事件重复触发。 */
function calls(command: string) {
  return ipc.mock.calls.filter(([name]) => name === command)
}

beforeEach(() => {
  request = 0
  setActivePinia(createPinia())
  ipc.mockReset().mockImplementation(respond)
})
afterEach(() => vi.useRealTimers())

it('同时手动、收起与退出时只提交一次，退出等待拼写草稿和同步', async () => {
  const library = useLibrary()
  const learn: Session = { mode: 'learn', draft: '', queue: [{ key: 'apple', stage: 'spell', attempts: 0, grade: 4 }],
    finished: 0, total: 1, marked: 0, mistakes: [], hint: false, chosen: null, revealed: false, options: [] }
  library.data = { task: { id: 1, book: 'A', name: 'A', random: false, spelling: true, batch: 10 },
    learn, words: [], review: null, progress: {}, version: 1 }
  await library.begin('learn')
  const cloud = useSync(library, () => 'appl')
  await cloud.refresh()
  await Promise.all([cloud.sync(), cloud.trigger('hide'), cloud.trigger('exit')])
  expect(calls('save_step')[0][1]).toMatchObject({ change: { session: { draft: 'appl' } } })
  expect(ipc.mock.calls.map(([name]) => name)).toEqual([
    'sync_status', 'save_step', 'sync_prepare', 'sync_finish', 'sync_status', 'finish_exit',
  ])
})

it('并发提交冲突会重新取得版本再提交，连续失败保留本地进度', async () => {
  const cloud = useSync(useLibrary(), () => undefined)
  ipc.mockImplementation(async command => {
    if (command === 'sync_finish') throw 'conflict'
    return respond(command)
  })
  await cloud.refresh()
  await cloud.trigger('startup')
  expect(calls('sync_finish').map(([, args]) => (args as { token: string }).token)).toEqual(['1', '2'])
  expect(cloud.failed.value).toBe(true)
  expect(cloud.status.value?.pending).toBe(1)
  ipc.mockImplementation(respond)
  await cloud.sync()
  expect(cloud.failed.value).toBe(false)
})

it('首次两端有数据时取消合并不会发布任何内容', async () => {
  const local = { ...empty, mastered: ['apple'] }
  const remote = { ...empty, mastered: ['banana'] }
  const cloud = useSync(useLibrary(), () => undefined)
  ipc.mockImplementation(async command => command === 'sync_prepare'
    ? { local, remote, base: null, token: '1' } : respond(command))
  await cloud.refresh()
  const done = cloud.sync()
  await vi.waitFor(() => expect(cloud.prompt.value?.title).toContain('都有学习记录'))
  cloud.prompt.value!.answer('cancel')
  await done
  expect(calls('sync_cancel')).toHaveLength(1)
  expect(calls('sync_finish')).toHaveLength(0)
})

it('收起时关闭联网开关，紧接的退出仍执行同步', async () => {
  const cloud = useSync(useLibrary(), () => undefined)
  ipc.mockImplementation(async command => command === 'sync_status'
    ? { configured: true, config: { ...config, hide: false } } : respond(command))
  await cloud.refresh()
  await Promise.all([cloud.trigger('hide'), cloud.trigger('exit')])
  expect(calls('sync_finish')).toHaveLength(1)
  expect(calls('finish_exit')).toHaveLength(1)
})

it('退出等待超过五秒后可取消退出，延迟到达的结果不会关闭窗口', async () => {
  vi.useFakeTimers()
  const cloud = useSync(useLibrary(), () => undefined)
  let release!: () => void
  const slow = new Promise<void>(resolve => { release = resolve })
  ipc.mockImplementation(async command => {
    if (command === 'sync_prepare') await slow
    return respond(command)
  })
  await cloud.refresh()
  const done = cloud.trigger('exit')
  await vi.advanceTimersByTimeAsync(5001)
  expect(cloud.prompt.value?.options.cancel).toBe('取消退出')
  cloud.prompt.value!.answer('cancel')
  release()
  await done
  expect(calls('finish_exit')).toHaveLength(0)
})

it('连接测试卡住时退出同样可取消，连接成功后不会继续退出', async () => {
  vi.useFakeTimers()
  const cloud = useSync(useLibrary(), () => undefined)
  let release!: () => void
  const slow = new Promise<void>(resolve => { release = resolve })
  ipc.mockImplementation(async command => {
    if (command === 'sync_configure') await slow
    return respond(command)
  })
  await cloud.refresh()
  const testing = cloud.configure(cloud.status.value!.config, 'test', false)
  const quitting = cloud.trigger('exit')
  await vi.advanceTimersByTimeAsync(5001)
  cloud.prompt.value!.answer('cancel')
  release()
  await Promise.all([testing, quitting])
  expect(calls('finish_exit')).toHaveLength(0)
  expect(calls('sync_prepare')).toHaveLength(0)
})

it('收起期间另一端标熟当前词，恢复时跳过并为下一道题生成选项', async () => {
  const library = useLibrary()
  const learn: Session = { mode: 'learn', draft: 'app', queue: [
    { key: 'apple', stage: 'spell', attempts: 0, grade: 4 },
    { key: 'pear', stage: 'choice', attempts: 0, grade: 4 },
  ], finished: 0, total: 2, marked: 0, mistakes: [], hint: false, chosen: null, revealed: false, options: [] }
  const task = { id: 1, book: 'A', name: 'A', random: false, spelling: true, batch: 10 }
  const words = ['apple', 'pear'].map(key => ({
    key, word: key, meaning: key, phonetic: '', uk: '', sentences: [], phrases: [], mnemonic: '', definition: '',
  }))
  const initial = { task, learn, words, review: null, progress: {}, version: 1 }
  library.data = initial
  await library.begin('learn')
  ipc.mockImplementation(async command => {
    if (command === 'overview') return { activeId: 1, tasks: [task], mastered: ['apple'], logs: [] }
    if (command === 'open_task') return initial
    if (command === 'sync_prepare') return { changed: true }
    return respond(command)
  })
  const cloud = useSync(library, () => 'app')
  await cloud.refresh()
  await cloud.trigger('show')
  expect(library.session?.queue[0].key).toBe('pear')
  expect(library.session?.options.sort()).toEqual(['apple', 'pear'])
  expect(library.session?.draft).toBe('')
})


it('保存新目标时提交新配置，并回读该目标的历史后同步', async () => {
  const cloud = useSync(useLibrary(), () => undefined)
  /** 只有保存命令成功后，状态查询才返回新目标。 */
  let saved = false
  ipc.mockImplementation(async (command, args) => {
    if (command === 'sync_configure') saved = true
    if (command === 'sync_status') return saved ? statusB : statusA
    if (command === 'sync_prepare') expect(saved).toBe(true)
    return respond(command)
  })
  await cloud.refresh()

  expect(await cloud.configure(statusB.config, 'fixture-secret', true)).toBe(true)

  expect(calls('sync_configure')).toEqual([['sync_configure', {
    config: statusB.config, secret: 'fixture-secret', save: true,
  }]])
  expect(ipc.mock.calls.map(([name]) => name)).toEqual([
    'sync_status', 'sync_configure', 'sync_status', 'sync_prepare', 'sync_finish', 'sync_status',
  ])
  expect(cloud.status.value).toMatchObject(statusB)
})

it('保存请求被拒绝时保留原目标和历史，不回读也不开始同步', async () => {
  const cloud = useSync(useLibrary(), () => undefined)
  ipc.mockImplementation(async command => {
    if (command === 'sync_configure') throw '连接验证失败'
    if (command === 'sync_status') return statusA
    return respond(command)
  })
  await cloud.refresh()

  expect(await cloud.configure(statusB.config, 'fixture-secret', true)).toBe(false)

  expect(cloud.status.value).toMatchObject(statusA)
  expect(cloud.configStale.value).toBe(false)
  expect(cloud.message.value).toBe('连接验证失败')
  expect(ipc.mock.calls.map(([name]) => name)).toEqual(['sync_status', 'sync_configure'])
})

it('新目标已保存但回读失败时暂停联网和恢复，重试只读取新目标及其历史', async () => {
  const cloud = useSync(useLibrary(), () => undefined)
  /** 已提交到后端的配置不会因状态查询失败而回滚。 */
  let saved = false
  /** 模拟回读失败，直到用户重试。 */
  let recover = false
  ipc.mockImplementation(async command => {
    if (command === 'sync_configure') saved = true
    if (command === 'sync_status') {
      if (!saved) return statusA
      if (!recover) throw '无法回读同步状态'
      return statusB
    }
    return respond(command)
  })
  await cloud.refresh()
  expect(await cloud.configure(statusB.config, 'fixture-secret', true)).toBe(false)

  await cloud.sync(statusA.history[0].id)
  expect(calls('sync_prepare')).toHaveLength(0)
  await cloud.configure(statusA.config, 'fixture-secret', false)
  await cloud.disconnect()
  await cloud.trigger('show')
  await cloud.trigger('hide')
  await cloud.trigger('exit')
  expect(calls('sync_prepare')).toHaveLength(0)
  expect(calls('sync_configure')).toHaveLength(1)
  expect(calls('sync_disconnect')).toHaveLength(0)
  expect(calls('finish_exit')).toHaveLength(1)
  expect(calls('sync_prepare')).toHaveLength(0)
  expect(cloud.configStale.value).toBe(true)
  expect(cloud.message.value).toBe('无法回读同步状态')

  recover = true
  await cloud.refresh()
  expect(cloud.configStale.value).toBe(false)
  expect(cloud.failed.value).toBe(false)
  expect(cloud.message.value).toBe('')
  expect(cloud.status.value).toMatchObject(statusB)
  expect(calls('sync_prepare')).toHaveLength(0)

  await cloud.sync(statusB.history[0].id)
  expect(calls('sync_prepare')).toEqual([['sync_prepare', { restore: statusB.history[0].id }]])
})

it('断开成功但回读失败时禁用旧恢复点，重试回读到未配置状态', async () => {
  const cloud = useSync(useLibrary(), () => undefined)
  /** 断开后的状态读取暂时失败。 */
  let disconnected = false
  /** 断开后使用后端返回的默认表单和空历史。 */
  const defaults = { ...statusA, configured: false, hasSecret: false, history: [], config: { ...statusA.config, endpoint: '' } }
  ipc.mockImplementation(async command => {
    if (command === 'sync_disconnect') disconnected = true
    if (command === 'sync_status') {
      if (disconnected) throw '无法回读断开后的状态'
      return statusA
    }
    return respond(command)
  })
  await cloud.refresh()
  expect(await cloud.disconnect()).toBe(false)

  await cloud.sync(statusA.history[0].id)
  expect(calls('sync_prepare')).toHaveLength(0)
  expect(cloud.configStale.value).toBe(true)

  ipc.mockResolvedValue(defaults)
  await cloud.refresh()
  expect(cloud.status.value).toMatchObject(defaults)
  expect(cloud.configStale.value).toBe(false)
  expect(calls('sync_disconnect')).toHaveLength(1)
})

it('旧目标的慢查询晚到时不会覆盖已回读的新目标及历史', async () => {
  const cloud = useSync(useLibrary(), () => undefined)
  /** 保留设置页普通查询的未完成响应，直到新目标已经回读。 */
  let finishOldRead!: (state: typeof statusA) => void
  const oldRead = new Promise<typeof statusA>(resolve => { finishOldRead = resolve })
  ipc.mockResolvedValueOnce(statusA).mockReturnValueOnce(oldRead)
  await cloud.refresh()
  const refreshing = cloud.refresh()

  ipc.mockImplementation(async command => command === 'sync_status' ? statusB : respond(command))
  expect(await cloud.configure(statusB.config, 'fixture-secret', true)).toBe(true)
  finishOldRead(statusA)
  await refreshing

  expect(cloud.status.value).toMatchObject(statusB)
})
