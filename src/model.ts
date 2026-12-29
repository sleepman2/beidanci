import type { CardInput } from 'ts-fsrs'

/** 新词学习和到期复习各自维护一份队列。 */
export type Mode = 'learn' | 'review'
/** 依次表示没想起、费力想起、顺利想起、轻松想起。 */
export type Grade = 1 | 2 | 3 | 4
/** 初识、正向回忆、反向回忆、拼写和复习。 */
export type Stage = 'choice' | 'recall' | 'reverse' | 'spell' | 'review'

/** 例句与短语共用双语结构。 */
export interface Pair {
  /** 英文原文。 */
  en: string
  /** 对应的中文译文。 */
  zh: string
}

/** 词本进入学习队列前统一清洗为该格式。 */
export interface Word {
  /** 去除两端空白并转小写的跨词本标识。 */
  key: string
  /** 保留原词大小写。 */
  word: string
  /** 首选音标，优先美音。 */
  phonetic: string
  /** 英式音标。 */
  uk: string
  /** 合并多词性的中文释义。 */
  meaning: string
  /** 可供切换的双语例句。 */
  sentences: Pair[]
  /** 常用短语。 */
  phrases: Pair[]
  /** 词本给出的助记方法。 */
  mnemonic: string
  /** 英文释义。 */
  definition: string
}

/** 任务可编辑的学习偏好。 */
export interface TaskForm {
  /** 用于区分同一词本的多轮学习。 */
  name: string
  /** 每组词数。 */
  batch: number
  /** 是否随机抽取未学单词。 */
  random: boolean
  /** 是否进行拼写测试。 */
  spelling: boolean
}

/** 数据库已保存的任务。 */
export interface Task extends TaskForm {
  /** 任务主键。 */
  id: number
  /** 导入时的词本名。 */
  book: string
}

/** 保留 FSRS 的原始数据，日期可经 JSON 往返。 */
export interface Progress {
  /** 下次复习的毫秒时间戳。 */
  due: number
  /** FSRS 记忆状态。 */
  card: CardInput
}

/** 同一单词每轮只有一个待答阶段。 */
export interface Item {
  /** 关联词条。 */
  key: string
  /** 当前题型。 */
  stage: Stage
  /** 本阶段已错次数。 */
  attempts: number
  /** 本组累计自评。 */
  grade: Grade
}

/** 逐题持久化的学习现场。 */
export interface Session {
  /** 当前学习类型。 */
  mode: Mode
  /** 本组上次应用的每组词数。同步可能分别选用两端的任务设置和答题断点。 */
  batch?: number
  /** 本组实际词数，等于已完成、已标熟和队列中的词数之和。 */
  total: number
  /** 队首是当前题。 */
  queue: Item[]
  /** 已完成数量。 */
  finished: number
  /** 需要加强的单词标识。 */
  mistakes: string[]
  /** 本组标熟数。 */
  marked: number
  /** 本组已完成或标熟的词键，旧断点仅记录数量。扩组时避免重复计入。 */
  processedKeys?: string[]
  /** 是否已经揭示答案。 */
  revealed: boolean
  /** 是否查看提示。 */
  hint: boolean
  /** 已选择的单词标识，空串表示不认识。 */
  chosen: string | null
  /** 未提交的拼写。 */
  draft: string
  /** 选择题选项标识，保证恢复时顺序一致。 */
  options: string[]
}

/** 活跃任务一次性读取，答题时只写变动。 */
export interface TaskData {
  /** 任务配置。 */
  task: Task
  /** 按原始顺序排列的词条。 */
  words: Word[]
  /** 以单词标识查询记忆状态。 */
  progress: Record<string, Progress>
  /** 新词学习断点。 */
  learn: Session | null
  /** 到期复习断点。 */
  review: Session | null
  /** 版本号用于拒绝重复提交。 */
  version: number
}

/** 一次回答对应一条事件。 */
export interface Log {
  /** 归属任务。 */
  taskId: number
  /** 回答的词条。 */
  key: string
  /** 学习或复习。 */
  mode: Mode
  /** 自评等级。 */
  grade: Grade
  /** 回答时间，单位毫秒。 */
  at: number
  /** 标记该词本轮的最后一道题，统计时只计一次。 */
  complete: boolean
}

/** 首屏与统计共享的跨任务数据。 */
export interface Overview {
  /** 本地任务列表。 */
  tasks: Task[]
  /** 上次打开的任务。 */
  activeId: number | null
  /** 跨任务熟词集合。 */
  mastered: string[]
  /** 最近的答题记录。 */
  logs: Log[]
}

/** 引擎完成一次回答后的结果。 */
export interface Outcome {
  /** 已轮转的新队列。 */
  session: Session
  /** 本题答题记录。 */
  log: Log
  /** 单词本轮完成时产生的记忆状态。 */
  progress?: Progress
}

/** 同一次 SQLite 事务写入的增量。 */
export interface Change {
  /** 目标学习队列。 */
  mode: Mode
  /** 当前进度或已结束的会话。 */
  session: Session | null
  /** 仅答题时追加日志。 */
  log?: Log
  /** 与日志里的单词关联。 */
  progress?: Progress
  /** 标熟或取消标熟。 */
  mastered?: { key: string; value: boolean }
}
