import { clearQuestion, schedule } from '../engine'
import type { Log, Progress, Session, TaskForm, Word } from '../model'

/** 日志归属由所在任务决定，本机自增编号只在 SQLite 层使用。 */
export interface SyncLog extends Omit<Log, 'taskId'> {
  /** 一次真实作答的跨设备标识。 */
  uid: string
}

/** 在合并期间由桌面端按任务标识保管不可修改的词本。 */
export interface SyncTask extends TaskForm {
  /** 同一本词书允许创建多个独立任务。 */
  uid: string
  /** 导入的词本名。 */
  book: string
  /** 合并时以空数组占位，提交时恢复词条。 */
  words: Word[]
  /** 学习断点。 */
  learn: Session | null
  /** 复习断点。 */
  review: Session | null
  /** 每个词的记忆卡片。 */
  progress: Record<string, Progress>
  /** 完整答题历史。 */
  logs: SyncLog[]
}

/** 双方以最后一次成功提交的快照为共同基线。 */
export interface Snapshot {
  /** 包含词本、进度和日志的任务。 */
  tasks: SyncTask[]
  /** 最近使用的任务标识。 */
  active: string | null
  /** 所有任务共享的熟词。 */
  mastered: string[]
}

/** JSON 对象键的序列化顺序可变，队列和日志数组的顺序则有意义。 */
function same(a: unknown, b: unknown): boolean {
  if (a === b) return true
  if (!a || !b || typeof a !== 'object' || typeof b !== 'object') return false
  if (Array.isArray(a)) return Array.isArray(b) && a.length === b.length && a.every((v, i) => same(v, b[i]))
  if (Array.isArray(b)) return false
  const entries = Object.entries(a)
  return entries.length === Object.keys(b).length && entries.every(([key, value]) =>
    Object.prototype.hasOwnProperty.call(b, key) && same(value, (b as Record<string, unknown>)[key]))
}

/** 答题时间相同时按固定标识排序，保证交换两端后得到相同的调度结果。 */
function compareLogs(a: SyncLog, b: SyncLog) {
  return a.at - b.at || (a.uid < b.uid ? -1 : Number(a.uid > b.uid))
}

/** 从共同记忆卡重放两端新完成的轮次，中间题目只参与答题统计。 */
function learning(base: SyncTask | undefined, local: SyncTask, remote: SyncTask) {
  const entries = new Map(local.logs.map(log => [log.uid, log]))
  for (const log of remote.logs) {
    const old = entries.get(log.uid)
    if (old && !same(old, log)) throw new Error('同一答题记录内容不一致，请检查同步数据')
    entries.set(log.uid, log)
  }
  const logs = [...entries.values()].sort(compareLogs)
  const previous = new Set(base?.logs.map(log => log.uid))
  const progress: Record<string, Progress> = Object.create(null)
  Object.assign(progress, base?.progress)
  // 历史版本中有卡片但缺结算日志时，保留已有卡片作为兜底。
  const updated = new Set<string>()
  for (const log of logs) {
    if (!log.complete || previous.has(log.uid)) continue
    const card = progress[log.key]
    const last = card?.card.last_review
    // 离线设备时钟落后时避免生成负的复习间隔。
    const at = last == null ? log.at : Math.max(log.at, new Date(last).getTime())
    progress[log.key] = schedule(card, log.grade, at)
    updated.add(log.key)
  }
  for (const source of [remote, local]) {
    for (const [key, card] of Object.entries(source.progress)) {
      if (!updated.has(key) && !same(card, base?.progress[key])) progress[key] = card
    }
  }
  return { logs, progress, updated }
}

/** 两端均推进队列时保留最近一次作答的现场，不拼接两个独立学习组。 */
function checkpoint(base: Session | null, local: SyncTask, remote: SyncTask, mode: 'learn' | 'review') {
  const left = local[mode]
  const right = remote[mode]
  if (same(left, right) || same(right, base)) return left
  if (same(left, base)) return right
  /** 旧设备导出的日志顺序可能不同，用时间与事件标识共同判断先后。 */
  function last(task: SyncTask) {
    let latest: SyncLog | undefined
    for (const log of task.logs) {
      if (log.mode === mode && (!latest || compareLogs(log, latest) > 0)) latest = log
    }
    return latest
  }
  const a = last(local)
  const b = last(remote)
  if (a && b && a.uid !== b.uid) return compareLogs(a, b) > 0 ? left : right
  if (a && !b) return left
  if (b && !a) return right
  return undefined
}

/** 标熟或在另一设备完成的词退出队列。队首改变时同时清除旧题的答案和拼写。 */
function filterQueue(session: Session | null, known: Set<string>, updated: Set<string>, task: SyncTask, source: SyncTask) {
  if (!session) return null
  const unmarked = session.queue.filter(item => !known.has(item.key))
  const queue = unmarked.filter(({ key }) => !updated.has(key) ||
    // 该端已按最新卡片开始下一轮复习时，保留现场。是否到期在恢复题面时判断。
    (session.mode === 'review' && same(source.progress[key], task.progress[key])))
  if (session.queue.length === queue.length) return session
  const marked = session.marked + session.queue.length - unmarked.length
  const next = { ...session, queue, marked, total: session.finished + marked + queue.length }
  return queue[0] === session.queue[0] ? next : clearQuestion(next)
}

/** 对比共同基线识别编辑和删除。人工选择只影响双方修改了同一内容的字段。 */
export function merge(base: Snapshot | null, local: Snapshot, remote: Snapshot, prefer?: 'local' | 'remote') {
  const conflicts: string[] = []
  /** 收集需要用户确认的分歧，预览阶段不会写入数据库。 */
  const choose = <T>(label: string, left: T, right: T): T => {
    if (!prefer) conflicts.push(label)
    return prefer === 'remote' ? right : left
  }

  const oldKnown = new Set(base?.mastered)
  const leftKnown = new Set(local.mastered)
  const rightKnown = new Set(remote.mastered)
  const known = new Set([...leftKnown, ...rightKnown].filter(key =>
    !oldKnown.has(key) || (leftKnown.has(key) && rightKnown.has(key))))
  const previous = new Map(base?.tasks.map(task => [task.uid, task]))
  const left = new Map(local.tasks.map(task => [task.uid, task]))
  const right = new Map(remote.tasks.map(task => [task.uid, task]))
  const tasks: SyncTask[] = []

  for (const uid of new Set([...left.keys(), ...right.keys()])) {
    const old = previous.get(uid)
    const a = left.get(uid)
    const b = right.get(uid)
    if (!a || !b) {
      const survivor = a ?? b!
      if (!old) {
        tasks.push(survivor)
      } else if (!same(old, survivor)) {
        const selected = choose('「' + old.name + '」一端已删除，另一端有新进度或设置', a, b)
        if (selected) tasks.push(selected)
      }
      continue
    }
    if (same(a, b) || same(b, old)) {
      tasks.push(a)
      continue
    }
    if (same(a, old)) {
      tasks.push(b)
      continue
    }
    // 一端恢复了更早的版本，旧卡片已失去共同基线，不能再从它重放另一端的新日志。
    if (old) {
      const leftLogs = new Set(a.logs.map(log => log.uid))
      const rightLogs = new Set(b.logs.map(log => log.uid))
      if (old.logs.some(log => !leftLogs.has(log.uid) || !rightLogs.has(log.uid))) {
        tasks.push(choose('「' + old.name + '」的历史记录已回退，请选择要保留的任务版本', a, b))
        continue
      }
    }
    const { logs, progress, updated } = learning(old, a, b)
    const task = { ...a, logs, progress }
    const labels = { name: '任务名称', batch: '分组大小', spelling: '拼写设置', random: '随机顺序' }
    for (const key of Object.keys(labels) as (keyof typeof labels)[]) {
      if (a[key] === b[key] || b[key] === old?.[key]) continue
      const value = a[key] === old?.[key] ? b[key] : choose('「' + a.name + '」' + labels[key], a[key], b[key])
      Object.assign(task, { [key]: value })
    }
    for (const mode of ['learn', 'review'] as const) {
      const saved = checkpoint(old?.[mode] ?? null, a, b, mode)
      const chosen = saved === undefined
        ? choose('「' + a.name + '」' + (mode === 'learn' ? '学习' : '复习') + '断点', a[mode], b[mode])
        : saved
      task[mode] = filterQueue(chosen, known, updated, task, chosen === a[mode] ? a : b)
    }
    tasks.push(task)
  }
  // 与 SQLite 导出顺序一致，防止不同设备的本机编号触发无意义的重新发布。
  tasks.sort((a, b) => a.uid < b.uid ? -1 : Number(a.uid > b.uid))
  const active = local.active === base?.active ? remote.active : local.active ?? remote.active
  const snapshot: Snapshot = {
    tasks, mastered: [...known].sort(),
    active: tasks.some(task => task.uid === active) ? active : tasks[0]?.uid ?? null,
  }
  return { snapshot, conflicts }
}
