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
