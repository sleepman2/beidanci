import { describe, expect, it } from 'vitest'
import { createEmptyCard, fsrs, Rating } from 'ts-fsrs'
import type { Grade, Progress, Session, TaskData, Word } from '../model'
import { answer, markCurrent, prepare, resumeSession, startSession } from './index'

// 用固定时钟验证到期边界和间隔，测试无需等待实际时间。
const NOW = Date.UTC(2026, 11, 24)

/** 构造只有题目所需内容的词条，允许单独控制释义。 */
function word(key: string, meaning = key): Word {
  return { key, word: key, phonetic: '', uk: '', meaning, sentences: [], phrases: [], mnemonic: '', definition: '' }
}

/** 组装测试任务，按每个用例覆盖任务设置和词本。 */
function taskData(words = [word('apple', '苹果'), word('pear', '梨'), word('peach', '桃')]): TaskData {
  return {
    task: { id: 1, name: '初中词本', book: '初中', batch: 10, random: false, spelling: false },
    words,
    progress: {},
    learn: null,
    review: null,
    version: 0,
  }
}

/** 经过存储格式往返，模拟退出后重新打开任务。 */
function resume<T>(value: T): T {
  return JSON.parse(JSON.stringify(value)) as T
}

/** 生成有真实历史的复习卡，并控制外层到期边界。 */
function learned(due: number): Progress {
  const learnedAt = due - 86_400_000
  const { card } = fsrs().next(createEmptyCard(learnedAt), learnedAt, Rating.Easy)
  return { due, card: { ...card, due } }
}

describe('学习会话', () => {
  it.each([10, 15, 20])('按词本顺序领取 %i 个尚未学习的词', (batch) => {
    const data = taskData(Array.from({ length: 25 }, (_, i) => word(`word${i}`)))
    data.task.batch = batch
    data.progress.word0 = learned(NOW - 1)
    data.progress.word3 = learned(NOW + 1)

    const session = startSession(data, 'learn', ['word1'], NOW)
    const keys = data.words.map(({ key }) => key).filter(key => !['word0', 'word1', 'word3'].includes(key))
    expect(session.queue.map(({ key }) => key)).toEqual(keys.slice(0, batch))
    expect(session).toMatchObject({ total: batch, finished: 0, marked: 0, mistakes: [] })
  })

  it('随机领取无重复新词，同一次调用的输入可以复现整组', () => {
    const data = taskData(Array.from({ length: 25 }, (_, i) => word(`word${i}`)))
    const ordered = startSession(data, 'learn', [], NOW)
    data.task.random = true

    const random = startSession(data, 'learn', [], NOW)
    const keys = random.queue.map(({ key }) => key)
    expect(new Set(keys).size).toBe(10)
    expect(random.queue).not.toEqual(ordered.queue)
    expect(startSession(data, 'learn', [], NOW)).toEqual(random)
    expect(startSession(data, 'learn', [], NOW + 1).queue).not.toEqual(random.queue)
  })

  it('选择项使用词键，正确释义与干扰释义各只出现一次', () => {
    const data = taskData([
      word('apple', '水果 苹果'), word('same', ' 水果  苹果 '), word('blank', ' '),
      word('pear', '梨'), word('peach', '桃'), word('plum', '李子'), word('grape', '葡萄'),
    ])
    const session = startSession(data, 'learn', [], NOW)
    expect(session.queue[0]).toMatchObject({ key: 'apple', stage: 'choice' })
    expect(session.options).toHaveLength(4)
    expect(session.options).toContain('apple')
    expect(session.options).not.toContain('same')
    expect(session.options).not.toContain('blank')
    expect(new Set(session.options).size).toBe(4)
    expect(prepare(data, resume(session))).toEqual(session)
  })

  it('没有不同释义时从回忆开始，少量干扰项仍可出选择题', () => {
    const sameMeanings = taskData([word('apple', '苹果'), word('same', '苹果')])
    expect(startSession(sameMeanings, 'learn', [], NOW)).toMatchObject({
      queue: [{ key: 'apple', stage: 'recall' }, { key: 'same', stage: 'choice' }],
      options: [],
    })
    const twoMeanings = taskData([word('apple', '苹果'), word('pear', '梨')])
    const choice = startSession(twoMeanings, 'learn', [], NOW)
    expect(choice.queue[0]?.stage).toBe('choice')
    expect([...choice.options].sort()).toEqual(['apple', 'pear'])
  })

  it('正常完成选择、回忆和反向回忆，每题一条日志，最后才写进度', () => {
    const data = taskData()
    const first = startSession(data, 'learn', ['pear', 'peach'], NOW)
    const selected: Session = { ...first, revealed: true, chosen: 'apple' }
    const choice = answer(data, selected, Rating.Good, NOW)
    expect(choice.log).toEqual({ taskId: 1, key: 'apple', mode: 'learn', grade: 3, at: NOW, complete: false })
    expect(choice.progress).toBeUndefined()
    expect(choice.session).toMatchObject({
      queue: [{ key: 'apple', stage: 'recall' }], revealed: false, chosen: null, options: [],
    })
    expect(selected).toMatchObject({ queue: [{ stage: 'choice' }], revealed: true, chosen: 'apple' })

    const recall = answer(data, choice.session, Rating.Easy, NOW + 1)
    expect(recall.session.queue[0]?.stage).toBe('reverse')
    expect(recall.progress).toBeUndefined()
    const reverse = answer(data, recall.session, Rating.Easy, NOW + 2)
    expect(reverse.session).toMatchObject({ queue: [], total: 1, finished: 1, marked: 0, mistakes: [], options: [] })
    expect(reverse.log).toMatchObject({ grade: Rating.Good, at: NOW + 2, complete: true })
    expect(reverse.progress?.card).toMatchObject({ reps: 1, last_review: NOW + 2 })
    expect(reverse.progress?.due).toBeGreaterThan(NOW + 2)
    expect(() => answer(data, reverse.session, Rating.Good, NOW + 3)).toThrow()
  })

  it('过关后隔三至五词进入下一阶段，错选后隔两至三词回练', () => {
    const data = taskData(Array.from({ length: 10 }, (_, i) => word(`word${i}`)))
    const first = startSession(data, 'learn', [], NOW)
    const otherKeys = first.queue.slice(1).map(({ key }) => key)

    const gaps = [NOW, NOW + 1, NOW + 2].map(time => {
      const right = answer(data, { ...first, revealed: true, chosen: 'word0' }, Rating.Good, time)
      const wrong = answer(data, { ...first, revealed: true, chosen: '' }, Rating.Again, time)

      for (const [outcome, stage, attempts] of [[right, 'recall', 0], [wrong, 'choice', 1]] as const) {
        expect(outcome.session.queue.find(({ key }) => key === 'word0')).toMatchObject({ stage, attempts })
        expect(outcome.session.queue.filter(({ key }) => key !== 'word0').map(({ key }) => key)).toEqual(otherKeys)
      }

      return {
        correct: right.session.queue.findIndex(({ key }) => key === 'word0'),
        incorrect: wrong.session.queue.findIndex(({ key }) => key === 'word0'),
      }
    })

    expect(new Set(gaps.map(({ correct }) => correct))).toEqual(new Set([3, 4, 5]))
    expect(new Set(gaps.map(({ incorrect }) => incorrect))).toEqual(new Set([2, 3]))
  })

  it('两词时过关或答错都自然排到队尾，恢复后保留组内失误', () => {
    const data = taskData()
    data.task.spelling = true
    const first = startSession(data, 'learn', ['peach'], NOW)
    const selected = resume({ ...first, revealed: true, chosen: 'pear' })
    const wrong = answer(data, selected, Rating.Good, NOW)
    expect(wrong.log).toMatchObject({ key: 'apple', grade: Rating.Again, complete: false })
    expect(wrong.session.queue).toMatchObject([{ key: 'pear' }, { key: 'apple', stage: 'choice', attempts: 1 }])
    expect(wrong.session.mistakes).toEqual(['apple'])

    let session = wrong.session
    for (const [key, stage] of [
      ['pear', 'choice'], ['apple', 'choice'], ['pear', 'recall'], ['apple', 'recall'],
      ['pear', 'reverse'], ['apple', 'reverse'],
    ]) {
      expect(session.queue[0]).toMatchObject({ key, stage })
      session = answer(data, session, Rating.Easy, NOW).session
    }
    expect(session.queue[0]).toMatchObject({ key: 'pear', stage: 'spell' })
    const wrongSpelling = answer(data, { ...session, draft: 'beer' }, Rating.Again, NOW)
    expect(wrongSpelling.session.queue).toMatchObject([{ key: 'apple' }, { key: 'pear', stage: 'spell', attempts: 1 }])
    expect(wrongSpelling.session).toMatchObject({ mistakes: ['apple', 'pear'], draft: '' })
    expect(wrongSpelling.progress).toBeUndefined()

    const restored = resume(wrongSpelling.session)
    expect(restored.queue[0]).toMatchObject({ key: 'apple', stage: 'spell' })
    const apple = answer(data, restored, Rating.Easy, NOW)
    expect(apple.log).toMatchObject({ key: 'apple', grade: Rating.Again, complete: true })
    expect(apple.session.queue[0]).toMatchObject({ key: 'pear', stage: 'spell', attempts: 1 })
    const done = answer(data, apple.session, Rating.Good, NOW)
    expect(done.log).toMatchObject({ key: 'pear', grade: Rating.Again, complete: true })
    expect(done.session).toMatchObject({ queue: [], total: 2, finished: 2, mistakes: ['apple', 'pear'] })
  })

  it('只有最后一词且一直忘记时，每个阶段第三次都能推进', () => {
    const data = taskData([word('apple', '苹果')])
    data.task.spelling = true
    let session = startSession(data, 'learn', [], NOW)
    for (const stage of ['recall', 'reverse', 'spell']) {
      for (let attempts = 0; attempts < 3; attempts++) {
        expect(session.queue[0]).toMatchObject({ key: 'apple', stage, attempts })
        const outcome = answer(data, session, Rating.Again, NOW)
        expect(outcome.log.complete).toBe(stage === 'spell' && attempts === 2)
        session = outcome.session
      }
    }
    expect(session).toMatchObject({ queue: [], total: 1, finished: 1, mistakes: ['apple'] })
  })

  it('提示随会话存储恢复，最终降分且不增加错题计数', () => {
    const data = taskData([word('apple')])
    data.learn = resume({ ...startSession(data, 'learn', [], NOW), hint: true, revealed: true })
    const recall = answer(data, data.learn, Rating.Good, NOW)
    const reverse = answer(data, resume(recall.session), Rating.Easy, NOW + 1)
    expect(reverse.log).toMatchObject({ grade: Rating.Hard, complete: true })
    expect(reverse.session.mistakes).toEqual([])
    expect(reverse.progress?.due).toBeGreaterThan(NOW + 1)
  })
})

describe('标熟和过滤', () => {
  it('移除后续熟词时保留队首输入，移除队首时清理并为新词补题', () => {
    const data = taskData()
    const initial = startSession(data, 'learn', [], NOW)
    const active = { ...initial, revealed: true, hint: true, chosen: 'apple', draft: 'app' }

    const later = resumeSession(data, active, new Set(['peach']), NOW)
    expect(later).toMatchObject({ total: 3, marked: 1, finished: 0, options: initial.options })
    expect(later).toMatchObject({ revealed: true, hint: true, chosen: 'apple', draft: 'app' })
    expect(resumeSession(data, later, new Set(['peach']), NOW)).toEqual(later)

    const skipped = resumeSession(data, later, new Set(['apple', 'peach']), NOW)
    expect(skipped).toEqual(markCurrent(later))
    expect(skipped).toMatchObject({ marked: 2, revealed: false, hint: false, chosen: null, draft: '', options: [] })
    expect(skipped.queue[0]?.key).toBe('pear')
    expect(prepare(data, skipped).options).toContain('pear')

    const done = markCurrent(skipped)
    expect(done).toMatchObject({ queue: [], total: 3, marked: 3, finished: 0, mistakes: [], options: [] })
    expect(prepare(data, done)).toEqual(done)
    expect(markCurrent(done)).toEqual(done)
  })
})

describe('到期复习', () => {
  it('恢复断点时重新判断到期日，保留未来卡片的排期并清除旧题答案', () => {
    const data = taskData([word('apple'), word('pear')])
    data.progress = { apple: learned(NOW), pear: learned(NOW - 1) }
    const saved = startSession(data, 'review', [], NOW)
    saved.queue.reverse()
    saved.revealed = true
    const pending = resumeSession(data, saved, new Set(), NOW - 1)
    expect(pending).toMatchObject({ total: 1, marked: 0, revealed: false, queue: [{ key: 'pear' }] })
    expect(resumeSession(data, saved, new Set(), NOW - 172_800_000).queue).toEqual([])
    expect(startSession(data, 'review', [], NOW).total).toBe(2)
  })

  it('按到期时间领取本任务已到期的未标熟词，包含恰好到期的词', () => {
    const data = taskData([word('exact'), word('older'), word('future'), word('fresh'), word('mastered')])
    data.progress = { exact: learned(NOW), older: learned(NOW - 1), future: learned(NOW + 1), mastered: learned(NOW), missing: learned(NOW) }
    const session = startSession(data, 'review', ['mastered'], NOW)
    expect(session).toMatchObject({ total: 2, options: [], queue: [{ key: 'older', stage: 'review' }, { key: 'exact', stage: 'review' }] })
  })

  it.each([10, 15, 20])('复习最多领取 %i 个最早到期的未标熟词', (batch) => {
    const data = taskData(Array.from({ length: 25 }, (_, i) => word(`word${i}`)))
    data.task.batch = batch
    for (const [i, { key }] of data.words.entries()) {
      data.progress[key] = learned(NOW - i)
    }

    const session = startSession(data, 'review', ['word24'], NOW)
    expect(session.total).toBe(batch)
    expect(session.queue.map(({ key }) => key)).toEqual(Array.from({ length: batch }, (_, i) => `word${23 - i}`))
  })

  it.each<Grade>([Rating.Again, Rating.Hard, Rating.Good, Rating.Easy])('复习评分 %i 交给 FSRS 并按新到期日安排下次', (grade) => {
    const data = taskData([word('apple')])
    const previous = learned(NOW)
    data.progress.apple = resume(previous)
    const session = startSession(data, 'review', [], NOW)

    let outcome = answer(data, session, grade, NOW)
    if (grade === Rating.Again) {
      expect(outcome.log.complete).toBe(false)
      expect(outcome.progress).toBeUndefined()
      outcome = answer(data, resume(outcome.session), Rating.Easy, NOW)
      expect(outcome.session.mistakes).toEqual(['apple'])
    }

    const expected = fsrs().next(previous.card, NOW, grade).card
    expect(outcome.log).toMatchObject({ key: 'apple', mode: 'review', grade, complete: true })
    expect(outcome.session).toMatchObject({ queue: [], finished: 1 })
    expect(outcome.progress?.due).toBe(expected.due.getTime())
    expect(outcome.progress?.card).toMatchObject({ reps: expected.reps, lapses: expected.lapses, last_review: NOW })
    expect(outcome.progress?.due).toBeGreaterThan(NOW)

    const progress = outcome.progress!
    data.progress.apple = resume(progress)
    expect(startSession(data, 'review', [], progress.due - 1).queue).toEqual([])
    expect(startSession(data, 'review', [], progress.due).queue[0]?.key).toBe('apple')
    expect(startSession(data, 'learn', [], progress.due).queue).toEqual([])
  })
})
