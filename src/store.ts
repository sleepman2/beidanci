import { computed, ref, shallowRef } from 'vue'
import { defineStore } from 'pinia'
import { invoke } from '@tauri-apps/api/core'
import { answer, isDue, markCurrent, prepare, resumeSession, startSession } from './engine'
import type { Change, Grade, Mode, Overview, Session, TaskData, TaskForm, Word } from './model'

/** 当前任务的词条只在切换任务时读取，按题同步 SQLite 已提交的增量。 */
export const useLibrary = defineStore('library', () => {
  /** 全局熟词、任务和答题统计。 */
  const overview = shallowRef<Overview>({ activeId: null, tasks: [], mastered: [], logs: [] })
  /** 大词本按不可变快照使用，避免将所有例句转成响应式代理。 */
  const data = shallowRef<TaskData>()
  /** 离开学习页后保留数据库中的两种断点。 */
  const mode = ref<Mode>()
  /** 撤销只允许回到紧邻的标熟前一题。 */
  const beforeMark = shallowRef<Session>()
  /** 当前窗口只允许一次写入在途。 */
  const busy = ref(false)
  /** 让调用页面直接展示保存或读取失败的原因。 */
  const error = ref('')
  /** 进入首页、窗口重新获得焦点及到期时更新。 */
  const now = ref(Date.now())
  /** 当前传给题面的持久化会话。 */
  const session = computed(() => mode.value && data.value?.[mode.value])
  /** 将跨任务词键索引为集合，按词查询时无需反复遍历。 */
  const mastered = computed(() => new Set(overview.value.mastered))
  /** 统计时把熟词和学完的词合并，避免同一单词被计算两次。 */
  const counts = computed(() => {
    let learned = 0
    let known = 0
    let due = 0
    let next = Infinity
    const current = data.value
    for (const word of current?.words ?? []) {
      if (mastered.value.has(word.key)) {
        known++
      } else {
        const record = current?.progress[word.key]
        if (!record) continue
        learned++
        if (isDue(record, now.value)) due++
        else next = Math.min(next, record.due)
      }
    }
    const total = current?.words.length ?? 0
    return { learned, known, due, next, total, remaining: total - learned - known }
  })

  /** 同一交互只执行一次，失败时保留上次保存成功的题面。 */
  async function run(operation: () => Promise<void>) {
    if (busy.value) return false
    busy.value = true
    error.value = ''
    try {
      await operation()
      return true
    } catch (reason) {
      error.value = reason instanceof Error ? reason.message : String(reason)
      return false
    } finally {
      busy.value = false
      now.value = Date.now()
    }
  }

  /** 载入指定任务并同步本地最近使用项。 */
  async function loadTask(id: number | null) {
    data.value = id === null ? undefined : await readTask(id)
    overview.value = { ...overview.value, activeId: id }
    mode.value = undefined
    beforeMark.value = undefined
  }

  /** 首次启动以及任务删除后，按最近使用记录选择一个可用任务。 */
  async function refresh() {
    overview.value = await invoke<Overview>('overview')
    await loadTask(overview.value.activeId ?? overview.value.tasks[0]?.id ?? null)
  }

  /** 本地打开、编辑其他任务和同步恢复时，按复习日志补齐旧断点可追溯的词键。 */
  async function readTask(id: number, activate = true): Promise<TaskData> {
    const saved = await invoke<TaskData>('open_task', { id, activate })
    const { review } = saved
    if (!review?.queue.length || !review.finished ||
        review.processedKeys?.length === review.finished + review.marked) return saved

    // 日志按时间倒序排列。中间题和新词结算都不占本组复习名额。
    const keys = new Set(review.processedKeys)
    let remaining = review.finished
    for (const log of overview.value.logs) {
      if (log.taskId !== id || log.mode !== 'review' || !log.complete) continue
      keys.add(log.key)
      remaining--
      if (remaining === 0) break
    }
    return { ...saved, review: { ...review, processedKeys: [...keys] } }
  }

  /** 调组时设置与两份断点一并提交，移出的词再次入组时从初始题型开始。 */
  function saveTask(id: number | undefined, form: TaskForm, book: string, words: Word[]) {
    return run(async () => {
      if (id === undefined) {
        // 直接采用刚提交的快照，避免二次读取失败后重试创建同一个任务。
        const createdId = await invoke<number>('create_task', { form, book, words })
        const task = { ...form, id: createdId, book }
        data.value = { task, words, version: 0, progress: {}, learn: null, review: null }
        overview.value = {
          ...overview.value, activeId: createdId, tasks: [...overview.value.tasks, task],
        }
      } else {
        // 编辑其他任务时只在需要调组的情况下读取它的学习现场。
        const active = data.value?.task.id === id ? data.value : undefined
        const previous = active?.task ?? overview.value.tasks.find(task => task.id === id)
        let resize: Pick<TaskData, 'version' | 'learn' | 'review'> | undefined
        if (previous && previous.batch !== form.batch) {
          // 两组共用同一份待保存设置和到期时间，读取快照时保留当前活动任务。
          const saved = active ?? await readTask(id, false)
          const updated = { ...saved, task: { ...saved.task, ...form } }
          const at = Date.now()
          resize = {
            version: saved.version,
            learn: saved.learn && resumeSession(updated, saved.learn, mastered.value, at, saved.task.batch),
            review: saved.review && resumeSession(updated, saved.review, mastered.value, at, saved.task.batch),
          }
        }
        const version = await invoke<number | null>('edit_task', { id, form, resize })
        const tasks = overview.value.tasks.map(task => task.id === id ? { ...task, ...form } : task)
        overview.value = { ...overview.value, tasks }
        if (active) {
          data.value = { ...active, ...resize, version: version ?? active.version, task: { ...active.task, ...form } }
        }
      }
    })
  }

  /** 删除后同时刷新统计与当前任务。 */
  function deleteTask(id: number) {
    return run(async () => {
      await invoke('delete_task', { id })
      await refresh()
    })
  }

  /** 即使来源任务已删除，仍可从全局熟词表恢复学习。 */
  function unmark(key: string) {
    return run(async () => {
      await invoke('remove_mastered', { key })
      overview.value = { ...overview.value, mastered: overview.value.mastered.filter(k => k !== key) }
    })
  }

  /** 用相同版本提交队列、日志、复习卡和熟词，数据库提交后才推进页面。 */
  async function commit(change: Change) {
    const current = data.value!
    const version = await invoke<number>('save_step', {
      id: current.task.id, version: current.version, change,
    })
    const { log, progress, mastered: mark } = change
    if (log && progress) current.progress[log.key] = progress
    data.value = { ...current, version, [change.mode]: change.session }
    if (log) overview.value.logs.unshift(log)
    if (mark) {
      const keys = new Set(overview.value.mastered)
      if (mark.value) keys.add(mark.key)
      else keys.delete(mark.key)
      overview.value = { ...overview.value, mastered: [...keys] }
    } else if (log) {
      overview.value = { ...overview.value }
    }
    beforeMark.value = undefined
  }

  /** 续学保留原题序，过滤在其他任务里标熟的词后再决定是否开新组。 */
  function begin(target: Mode) {
    return run(async () => {
      const current = data.value!
      const keys = overview.value.mastered
      const saved = current[target]
      const at = Date.now()
      const pending = saved && resumeSession(current, saved, mastered.value, at)
      const next = pending?.queue.length
        ? prepare(current, pending)
        : startSession(current, target, keys, at)
      if (next.queue.length && next !== saved) await commit({ mode: target, session: next })
      mode.value = next.queue.length ? target : undefined
      beforeMark.value = undefined
    })
  }

  /** 保存选择、提示或揭晓后的状态，避免重启时重复作答。 */
  function update(next: Session) {
    return run(() => commit({ mode: next.mode, session: next }))
  }

  /** 评分只在答案已展示后进行。 */
  function grade(value: Grade) {
    const current = session.value
    if (!current?.revealed) return
    return run(() => commit({ mode: current.mode, ...answer(data.value!, current, value, Date.now()) }))
  }

  /** 标熟前保留可直接恢复的题目及选项。 */
  function mark() {
    return run(async () => {
      const current = session.value!
      const key = current.queue[0].key
      const next = prepare(data.value!, markCurrent(current))
      await commit({ mode: current.mode, session: next, mastered: { key, value: true } })
      beforeMark.value = current
    })
  }

  /** 撤销标熟与恢复队列同事务提交。 */
  function undo() {
    const previous = beforeMark.value
    if (!previous) return
    return run(() => commit({
      mode: previous.mode, session: previous,
      mastered: { key: previous.queue[0].key, value: false },
    }))
  }

  /** 返回首页和同步前共用草稿保存路径，已提交的内容无需再次写入。 */
  async function saveDraft(draft?: string) {
    const current = session.value
    if (current && draft !== undefined && draft !== current.draft) {
      await commit({ mode: current.mode, session: { ...current, draft } })
    }
  }

  /** 合并期间串行处理学习写入。当前任务仍在时，恢复相应模式的最新断点。 */
  function synchronize(draft: string | undefined, operation: () => Promise<boolean>) {
    return run(async () => {
      await saveDraft(draft)
      const previous = data.value?.task.id
      const previousVersion = data.value?.version
      const undoMark = beforeMark.value
      const target = mode.value
      if (await operation()) {
        await refresh()
        const current = data.value
        if (target && current && current.task.id === previous && current[target]) {
          // 换题后选项需要依赖本机完整词本生成，远端标熟或推迟的题目应跳过。
          const pending = resumeSession(current, current[target], mastered.value, Date.now())
          data.value = { ...current, [target]: prepare(current, pending) }
          // 其他任务更新不影响撤销。当前题面或标记已变化时，旧队列无法安全回放。
          if (undoMark && current.version === previousVersion && pending === current[target] &&
              mastered.value.has(undoMark.queue[0].key)) beforeMark.value = undoMark
          mode.value = target
        }
      }
    })
  }

  /** 返回首页前保存还未检查的拼写输入。 */
  function leave(draft?: string) {
    return run(async () => {
      await saveDraft(draft)
      mode.value = undefined
      beforeMark.value = undefined
    })
  }

  return {
    overview, data, session, mastered, counts, now, busy, error, beforeMark,
    /** 应用启动或读取失败后重新加载。 */
    init: () => run(refresh),
    /** 切换时只请求新任务的快照。 */
    select: (id: number) => run(() => loadTask(id)),
    saveTask, deleteTask, unmark, begin, update, grade, mark, undo, leave, synchronize,
  }
})
