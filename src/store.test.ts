import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, expect, it, vi } from 'vitest'
import { invoke } from '@tauri-apps/api/core'
import { schedule, startSession } from './engine'
import type { TaskData } from './model'
import { useLibrary } from './store'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }))

/** 同一任务保留新词和复习断点，前二十个词均已到期。 */
function taskData(id: number): TaskData {
  const words = Array.from({ length: 40 }, (_, i) => ({
    key: 'word' + i, word: 'word' + i, meaning: '词' + i, phonetic: '', uk: '',
    sentences: [], phrases: [], mnemonic: '', definition: '',
  }))
  const data: TaskData = {
    task: { id, book: '词表', name: '练习', batch: 20, random: false, spelling: false },
    words, progress: {}, learn: null, review: null, version: 5,
  }
  for (const word of words.slice(0, 20)) data.progress[word.key] = schedule(undefined, 3, 0)
  data.learn = startSession(data, 'learn', [], Date.now())
  data.review = startSession(data, 'review', [], Date.now())
  return data
}

beforeEach(() => {
  setActivePinia(createPinia())
  vi.mocked(invoke).mockReset()
})

it('连续调组立即更新两份断点，移出的半熟词重新领取，继续作答沿用新版本', async () => {
  const library = useLibrary()
  const data = taskData(1)
  data.learn!.queue[11].stage = 'reverse'
  library.data = data
  library.overview = { tasks: [data.task], activeId: 1, mastered: [], logs: [] }
  vi.mocked(invoke).mockResolvedValueOnce(6).mockResolvedValueOnce(7).mockResolvedValueOnce(8)
  await library.saveTask(1, { ...data.task, batch: 10 }, '', [])
  expect(library.data?.learn?.queue).toEqual(data.learn!.queue.slice(0, 10))
  expect(library.data?.review?.queue).toEqual(data.review!.queue.slice(0, 10))
  await library.saveTask(1, { ...data.task, batch: 15 }, '', [])
  expect(library.data?.learn?.queue[11]).toMatchObject({ key: 'word31', stage: 'choice' })
  expect(library.data?.review?.queue).toHaveLength(15)
  expect(library.overview.tasks[0].batch).toBe(15)
  await library.begin('learn')
  await library.mark()
  expect(invoke).toHaveBeenLastCalledWith('save_step', expect.objectContaining({ version: 7 }))
  expect(library.session?.marked).toBe(1)
})

it('保存冲突时保留原设置、题面和进度', async () => {
  const library = useLibrary()
  const data = taskData(1)
  library.data = data
  library.overview = { tasks: [data.task], activeId: 1, mastered: [], logs: [] }
  const original = structuredClone(data)
  vi.mocked(invoke).mockRejectedValueOnce('版本冲突')
  expect(await library.saveTask(1, { ...data.task, batch: 10 }, '', [])).toBe(false)
  expect(library.data).toEqual(original)
  expect(library.overview.tasks[0].batch).toBe(20)
  expect(library.error).toBe('版本冲突')
})

it.each(['本地编辑', '同步恢复'])('%s 扩组时按该任务的结算日志排除旧断点已复习的词', async mode => {
  const library = useLibrary()
  const data = taskData(1)
  data.task.batch = 10
  data.review = startSession(data, 'review', [], Date.now())
  data.review.queue.shift()
  data.review.finished = 1
  if (mode === '本地编辑') delete data.review.batch
  else data.task.batch = 15
  const overview = {
    tasks: [data.task], activeId: 1, mastered: [],
    logs: [
      { taskId: 2, key: 'word14', mode: 'review', grade: 3, at: 3, complete: true },
      { taskId: 1, key: 'word13', mode: 'review', grade: 1, at: 2, complete: false },
      { taskId: 1, key: 'word0', mode: 'review', grade: 3, at: 1, complete: true },
    ],
  }
  vi.mocked(invoke).mockResolvedValueOnce(overview).mockResolvedValueOnce(data).mockResolvedValueOnce(6)
  await library.init()
  if (mode === '本地编辑') await library.saveTask(1, { ...data.task, batch: 15 }, '', [])
  else await library.begin('review')
  expect(library.data?.review?.queue.map(item => item.key)).toEqual(data.words.slice(1, 15).map(word => word.key))
})

it('编辑其他任务时按该任务的版本和断点调组，保留活动任务', async () => {
  const library = useLibrary()
  const active = taskData(1)
  const other = taskData(2)
  other.version = 9
  library.data = active
  library.overview = { tasks: [active.task, other.task], activeId: 1, mastered: [], logs: [] }
  vi.mocked(invoke).mockResolvedValueOnce(other).mockResolvedValueOnce(10)
  await library.saveTask(2, { ...other.task, batch: 10 }, '', [])
  expect(invoke).toHaveBeenCalledWith('open_task', { id: 2, activate: false })
  expect(vi.mocked(invoke).mock.calls[1][1]).toMatchObject({
    id: 2, resize: { version: 9, learn: { total: 10 }, review: { total: 10 } },
  })
  expect(library.data).toBe(active)
  expect(library.overview.activeId).toBe(1)
  expect(library.overview.tasks[1].batch).toBe(10)
})
