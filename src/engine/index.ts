import { createEmptyCard, fsrs, Rating, type Card } from 'ts-fsrs'
import type { Grade, Mode, Outcome, Progress, Session, Stage, TaskData } from '../model'

// 每个阶段答错最多出现三次，第三次后保留低分并继续。
const MAX_ATTEMPTS = 3

// 选择题最多显示四项，至少需要一个释义不同的干扰项。
const MAX_OPTIONS = 4

// 跟随学习阶段推进，拼写开关在反向回忆结束时检查。
const NEXT_STAGE: Record<Stage, Stage | undefined> = {
  choice: 'recall',
  recall: 'reverse',
  reverse: 'spell',
  spell: undefined,
  review: undefined,
}

// 关闭间隔扰动，同一张卡和答题时间总是得到相同进度。
const scheduler = fsrs({ enable_fuzz: false })

/** 用调用方提供的种子洗牌，学习顺序可以从相同输入复现。 */
function shuffle<T>(values: readonly T[], seed: number): T[] {
  const result = [...values]
  for (let i = result.length - 1; i > 0; i--) {
    seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0
    const j = Math.floor((seed / 0x100000000) * (i + 1))
    const value = result[i]
    result[i] = result[j]
    result[j] = value
  }
  return result
}

/** 只取已保存的词条进度，避免把词键当成对象原型属性。 */
function getProgress(data: TaskData, key: string): Progress | undefined {
  return Object.prototype.hasOwnProperty.call(data.progress, key) ? data.progress[key] : undefined
}

/** 清除只属于队首的界面状态，供换题和跳过共用。 */
export function clearQuestion(session: Session): Session {
  return { ...session, revealed: false, hint: false, chosen: null, draft: '', options: [] }
}

/** 统一释义中的空白，避免几个选项在界面上看起来一样。 */
function normalizeMeaning(meaning: string): string {
  return meaning.trim().replace(/\s+/g, ' ')
}

/** 为队首选择题补齐选项，选项已存在时保留中断前的顺序。 */
export function prepare(data: TaskData, session: Session): Session {
  const current = session.queue[0]
  if (!current || current.stage !== 'choice' || session.options.length > 0) return session

  // 词键与尝试次数决定干扰项的起点和位置，恢复会话时无需额外保存随机状态。
  let seed = current.attempts
  for (const character of current.key) {
    seed = (Math.imul(seed, 31) + (character.codePointAt(0) ?? 0)) >>> 0
  }

  const words = data.words
  const correctMeaning = normalizeMeaning(words.find(word => word.key === current.key)?.meaning ?? '')
  const options = [current.key]
  const meanings = new Set([correctMeaning])
  for (let i = 0; correctMeaning && i < words.length && options.length < MAX_OPTIONS; i++) {
    const candidate = words[(seed + i) % words.length]
    const meaning = normalizeMeaning(candidate.meaning)
    if (!meaning || meanings.has(meaning)) continue
    meanings.add(meaning)
    options.push(candidate.key)
  }

  if (options.length === 1) {
    // 只有一个可用释义时直接从回忆开始，避免出只能猜中或无法区分的题。
    const [, ...rest] = session.queue
    return clearQuestion({ ...session, queue: [{ ...current, stage: 'recall', attempts: 0 }, ...rest] })
  }

  return { ...session, options: shuffle(options, seed) }
}

/** 首页、组建和恢复复习队列按相同的到期时间判断。 */
export function isDue(progress: Progress, now: number) {
  return progress.due <= now
}

/** 开组与扩组共用候选顺序和初始题型，扩组时同时排除已经入队的词。 */
function selectItems(data: TaskData, mode: Mode, excluded: ReadonlySet<string>, now: number, limit: number): Session['queue'] {
  const available = data.words.map(word => word.key).filter(key => !excluded.has(key))
  let keys: string[]

  if (mode === 'learn') {
    const candidates = available.filter(key => !getProgress(data, key))
    const ordered = data.task.random ? shuffle(candidates, now + data.task.id) : candidates
    keys = ordered.slice(0, limit)
  } else {
    const availableKeys = new Set(available)
    keys = Object.entries(data.progress)
      .filter(([key, progress]) => availableKeys.has(key) && isDue(progress, now))
      .sort(([, left], [, right]) => left.due - right.due)
      .slice(0, limit)
      .map(([key]) => key)
  }

  return keys.map(key => ({ key, stage: mode === 'learn' ? 'choice' : 'review', attempts: 0, grade: Rating.Easy }))
}

/** 按组容量选取未学新词或已到期复习词，两者都跳过熟词。 */
export function startSession(data: TaskData, mode: Mode, mastered: string[], now: number): Session {
  const queue = selectItems(data, mode, new Set(mastered), now, data.task.batch)
  return prepare(data, {
    mode,
    batch: data.task.batch,
    total: queue.length,
    queue,
    finished: 0,
    mistakes: [],
    marked: 0,
    revealed: false,
    hint: false,
    chosen: null,
    draft: '',
    options: [],
  })
}

/** 为当前题写日志，只有词条完成全部阶段后才更新一次 FSRS 卡片。 */
export function answer(data: TaskData, session: Session, grade: Grade, now: number): Outcome {
  const [current, ...rest] = session.queue
  if (!current) throw new Error('当前没有待作答的单词。')

  const wrongChoice = current.stage === 'choice' && session.chosen !== null && session.chosen !== current.key
  const questionGrade = wrongChoice ? Rating.Again : grade
  const failed = questionGrade === Rating.Again
  const mistakes = failed && !session.mistakes.includes(current.key)
    ? [...session.mistakes, current.key]
    : session.mistakes

  // 提示使本题降一级，词条取组内最低分。提示降到 Again 时仍按用户作答推进。
  const adjustedGrade = session.hint ? Math.max(Rating.Again, questionGrade - 1) : questionGrade
  const finalGrade = Math.min(current.grade, adjustedGrade) as Grade
  const attempts = current.attempts + 1
  const retry = failed && attempts < MAX_ATTEMPTS
  const nextStage = current.stage === 'reverse' && !data.task.spelling ? undefined : NEXT_STAGE[current.stage]
  const stage = retry ? current.stage : nextStage
  const complete = stage === undefined

  if (stage) {
    // 答错后隔 2 至 3 词，通过后隔 3 至 5 词。剩余词数不足时 splice 自然插到队尾。
    const minimumGap = failed ? 2 : 3
    const gap = minimumGap + ((now >>> 0) % minimumGap)
    rest.splice(gap, 0, { ...current, stage, attempts: retry ? attempts : 0, grade: finalGrade })
  }

  const outcome: Outcome = {
    session: prepare(data, clearQuestion({
      ...session,
      queue: rest,
      mistakes,
      finished: session.finished + Number(complete),
    })),
    log: {
      taskId: data.task.id,
      key: current.key,
      mode: session.mode,
      grade: complete ? finalGrade : questionGrade,
      at: now,
      complete,
    },
  }

  if (complete) {
    outcome.session.processedKeys = [...(session.processedKeys ?? []), current.key]
    outcome.progress = schedule(getProgress(data, current.key), finalGrade, now)
  }

  return outcome
}

/** 本机结算与跨设备重放共用同一套 FSRS 参数和毫秒时间格式。 */
export function schedule(progress: Progress | undefined, grade: Grade, now: number): Progress {
  const at = new Date(now)
  const { card } = scheduler.next(progress?.card ?? createEmptyCard<Card>(at), at, grade)
  const due = card.due.getTime()
  return { due, card: { ...card, due, last_review: card.last_review?.getTime() ?? null } }
}

/** 标熟时从本组移除当前词，调用方负责同时保存全局标记。 */
export function markCurrent(session: Session): Session {
  if (session.queue.length === 0) return session
  return filterSession(session, new Set([session.queue[0].key]))
}

/** 标熟、续学和同步统一记录移出的熟词，其他失效题目只从本组扣除。 */
export function filterSession(session: Session, mastered: ReadonlySet<string>, eligible?: (key: string) => boolean): Session {
  const markedKeys: string[] = []
  const queue = session.queue.filter(({ key }) => {
    if (!mastered.has(key)) return eligible?.(key) ?? true
    markedKeys.push(key)
    return false
  })
  if (queue.length === session.queue.length) return session

  const marked = session.marked + markedKeys.length
  const filtered = { ...session, queue, marked, total: session.finished + marked + queue.length }
  if (markedKeys.length) filtered.processedKeys = [...(session.processedKeys ?? []), ...markedKeys]
  return queue[0] === session.queue[0] ? filtered : clearQuestion(filtered)
}

/** 续学先过滤熟词与未到期卡片，只有组大小变更时才调整剩余队列。 */
export function resumeSession(
  data: TaskData, session: Session, mastered: ReadonlySet<string>, now: number,
  previousBatch = session.batch ?? data.task.batch,
): Session {
  const pending = filterSession(session, mastered, key => session.mode === 'learn' || isDue(data.progress[key], now))
  if (!pending.queue.length) return pending

  // 同步合并时没有完整词本，恢复时再按最终设置调组。旧断点可能因词量不足而少于目标。
  const { batch } = data.task
  if (previousBatch === batch && pending.total <= batch) return pending

  const processed = pending.finished + pending.marked
  // 旧版标熟后又取消的词可能没有留下词键，本组最多计入整个词本的词数。
  const capacity = Math.min(batch, data.words.length)
  let { queue, mistakes } = pending
  if (batch < pending.total) {
    // 已完成与已标熟合计达到目标时按实际数量结束，否则只保留队列前缀。
    const remaining = Math.max(0, batch - processed)
    const removed = new Set(queue.slice(remaining).map(({ key }) => key))
    queue = queue.slice(0, remaining)
    mistakes = mistakes.filter(key => !removed.has(key))
  } else if (batch > previousBatch && capacity > pending.total) {
    // 缩小未满的组时只截断，刚到期的复习词留到下一组。
    const excluded = new Set(mastered)
    // 复习卡可能在本组结束前再次到期，标熟也可能在熟词本中撤销。
    for (const key of pending.processedKeys ?? []) excluded.add(key)
    for (const { key } of queue) excluded.add(key)
    const added = selectItems(data, pending.mode, excluded, now, capacity - pending.total)
    if (added.length) queue = [...queue, ...added]
  }

  const resized = { ...pending, batch, queue, mistakes, total: processed + queue.length }
  if (!queue.length) return clearQuestion(resized)
  return queue[0] === session.queue[0] ? resized : prepare(data, resized)
}
