import { expect, it } from 'vitest'
import { answer, resumeSession, schedule, startSession } from '../engine'
import type { TaskData } from '../model'
import { merge, type Snapshot, type SyncLog, type SyncTask } from './merge'

/** 共同基线保留一组尚未提交的拼写题。 */
function task(uid = 't'): SyncTask {
  return {
    uid, book: '常用词', name: '晨读', batch: 10, spelling: true, random: false,
    words: [], logs: [], progress: {}, review: null,
    learn: {
      mode: 'learn', total: 2, finished: 0, draft: 'ap', hint: false, revealed: false,
      marked: 0, mistakes: [], chosen: null, options: [],
      queue: ['apple', 'pear'].map(key => ({ key, stage: 'spell', attempts: 0, grade: 3 })),
    },
  }
}

/** 独立构造设备数据，避免对象共享掩盖意外的原地修改。 */
function snapshot(...tasks: SyncTask[]): Snapshot {
  return { tasks, mastered: ['good'], active: tasks[0]?.uid ?? null }
}

/** 一次真实结算的输入与对应的记忆卡片。 */
function record(target: SyncTask, uid: string, key: string, at: number, grade: SyncLog['grade']) {
  target.logs.push({ uid, key, at, grade, mode: 'review', complete: true })
  target.progress[key] = schedule(target.progress[key], grade, at)
}

it('同名任务保留独立身份，首次合并能看到两个学习轮次', () => {
  const { snapshot: combined, conflicts } = merge(null, snapshot(task('x')), snapshot(task('y')))
  expect(combined.tasks.map(t => t.uid)).toEqual(['x', 'y'])
  expect(conflicts).toEqual([])
})

it('在不同设备编辑不同设置和熟词时分别应用，删除传播给未编辑的一端', () => {
  const base = snapshot(task(), task('deleted'))
  const a = structuredClone(base)
  a.tasks[0].batch = 20
  a.mastered = []
  a.tasks.pop()
  const b = structuredClone(base)
  b.tasks[0].name = '晚读'
  b.mastered.push('new')
  const result = merge(base, a, b)
  expect(result.conflicts).toEqual([])
  expect(result.snapshot.mastered).toEqual(['new'])
  expect(result.snapshot.tasks).toHaveLength(1)
  expect(result.snapshot.tasks[0]).toMatchObject({ name: '晚读', batch: 20 })
})

it('删除和学习冲突时等待选择，保留另一端完整的学习记录', () => {
  const active = task()
  record(active, 'new-log', 'pear', 1740000000000, 4)
  const args = [snapshot(task()), snapshot(), snapshot(active)] as const
  expect(merge(...args).conflicts).toHaveLength(1)
  expect(merge(...args, 'remote').snapshot.tasks[0].logs).toEqual(active.logs)
  expect(merge(...args, 'local').snapshot.tasks).toEqual([])
})

it('两端完成不同词时合并进度，换题后清除另一道题的拼写输入', () => {
  const a = task()
  const b = task()
  record(a, 'one', 'apple', 1740000000000, 2)
  record(b, 'two', 'banana', 1740000000001, 4)
  const result = merge(snapshot(task()), snapshot(a), snapshot(b))
  const combined = result.snapshot.tasks[0]
  expect(Object.keys(combined.progress).sort()).toEqual(['apple', 'banana'])
  expect(combined.learn?.queue.map(item => item.key)).toEqual(['pear'])
  expect(combined.learn?.draft).toBe('')
})

it('双端复习同词按事件顺序从共同卡片复算，重复同步和交换设备顺序结果一致', () => {
  const base = task()
  const start = Date.UTC(2026, 3, 2)
  record(base, 'known', 'pear', start, 4)
  const a = structuredClone(base)
  const b = structuredClone(base)
  const early = start + 86_400_000
  const late = early + 7_200_000
  record(a, 'late', 'pear', late, 1)
  record(b, 'early', 'pear', early, 3)
  b.logs.push({ uid: 'middle', key: 'pear', mode: 'learn', at: late - 1, grade: 1, complete: false })
  const combined = merge(snapshot(base), snapshot(a), snapshot(b)).snapshot
  const expected = schedule(schedule(base.progress.pear, 3, early), 1, late)
  expect(combined.tasks[0].progress.pear).toEqual(expected)
  expect(combined.tasks[0].logs).toHaveLength(4)
  expect(merge(snapshot(base), snapshot(b), snapshot(a)).snapshot).toEqual(combined)
  expect(merge(snapshot(base), snapshot(a), combined).snapshot).toEqual(combined)
})

it('并发修改同一份拼写草稿必须提示选择，独立设置仍然合并', () => {
  const a = task()
  const b = task()
  a.learn!.draft = 'app'
  a.batch = 20
  b.learn!.draft = 'appl'
  b.random = true
  const args = [snapshot(task()), snapshot(a), snapshot(b)] as const
  expect(merge(...args).conflicts).toHaveLength(1)
  expect(merge(...args, 'remote').snapshot.tasks[0]).toMatchObject({
    batch: 20, random: true, learn: { draft: 'appl' },
  })
})

it.each([[20, 10], [10, 20]])('一端将每组 %i 改为 %i，另一端刚作答，续学时同时采用新目标和最新题面', (before, after) => {
  const data: TaskData = {
    task: { id: 1, name: '晨读', book: '常用词', batch: before, spelling: false, random: false },
    words: Array.from({ length: 20 }, (_, i) => ({
      key: 'word' + i, word: 'word' + i, meaning: '词' + i, phonetic: '', uk: '',
      sentences: [], phrases: [], mnemonic: '', definition: '',
    })),
    version: 0, progress: {}, learn: null, review: null,
  }
  const now = Date.UTC(2026, 11, 28)
  const first = startSession(data, 'learn', [], now)
  const base = snapshot({ ...task(), batch: before, learn: first })
  const edited = structuredClone(base)
  const studied = structuredClone(base)
  const next = answer(data, first, 3, now)
  studied.tasks[0].learn = next.session
  studied.tasks[0].logs = [{ ...next.log, uid: 'first' }]
  data.task.batch = after
  edited.tasks[0].batch = after
  edited.tasks[0].learn = resumeSession(data, first, new Set(), now)

  const merged = merge(base, edited, studied).snapshot.tasks[0]
  expect(merged.batch).toBe(after)
  const resumed = resumeSession(data, merged.learn!, new Set(), now)
  expect(resumed.total).toBe(after)
  expect(resumed.queue[0]).toEqual(next.session.queue[0])
  expect(resumed.queue.find(item => item.key === 'word0')?.stage).toBe('recall')
  expect(resumeSession(data, resumed, new Set(), now)).toBe(resumed)
})

it('恢复早期版本遇到离线学习时选择完整任务，避免旧卡片再次生效', () => {
  const base = task()
  record(base, 'original', 'pear', 1740000000000, 3)
  const edited = structuredClone(base)
  record(edited, 'new', 'apple', 1740000001000, 4)
  const args = [snapshot(base), snapshot(edited), snapshot(task())] as const
  expect(merge(...args).conflicts).toHaveLength(1)
  expect(merge(...args, 'remote').snapshot.tasks[0].progress).toEqual({})
  expect(merge(...args, 'local').snapshot.tasks[0]).toEqual(edited)
})

it('同一毫秒离线答题按日志标识重放，交换设备结果一致', () => {
  const a = task()
  const b = task()
  const at = 1740000000000
  record(a, 'b', 'pear', at, 2)
  record(b, 'a', 'pear', at, 4)
  const forward = merge(snapshot(task()), snapshot(a), snapshot(b)).snapshot
  expect(forward).toEqual(merge(snapshot(task()), snapshot(b), snapshot(a)).snapshot)
  expect(forward.tasks[0].progress.pear).toEqual(schedule(schedule(undefined, 4, at), 2, at))
})
