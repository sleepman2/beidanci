import type { Word, Pair } from '../model'
import { repairSentence } from './sentences'

/** 进度只按单层键存取，普通对象没有名为 prototype 的继承属性。 */
const unsafeKeys = new Set(['__proto__', 'constructor'])

/** 把解析结果限制在未知类型，并统一使用中文格式错误。 */
function readJson(text: string, formatError: string): unknown {
  try {
    return JSON.parse(text)
  } catch {
    throw new Error(formatError)
  }
}

/** 在访问外部对象的字段前验证其结构。 */
function readObject(value: unknown, field: string): Record<string, unknown> {
  if (typeof value !== 'object' || value === null || Array.isArray(value)) {
    throw new Error(`${field} 必须是对象`)
  }
  return value as Record<string, unknown>
}

/** 在读取外部列表前保留元素的未知类型。 */
function readArray(value: unknown, field: string): unknown[] {
  if (!Array.isArray(value)) throw new Error(`${field} 必须是数组`)
  return value
}

/** 可选文本缺省时使用空字符串，保留文本中的标点和 Unicode 字符。 */
function readText(value: unknown, field: string, required = false): string {
  if (value === undefined && !required) return ''
  if (typeof value !== 'string') throw new Error(`${field} 必须是字符串`)

  /** 只去掉首尾空白，避免改变词头拼写和释义内容。 */
  const text = value.trim()
  if (required && !text) throw new Error(`${field} 不能为空`)
  return text
}

/** 读取双语列表，并在错误中定位到具体条目和字段。 */
function readPairs(value: unknown, field: string, enKey = 'en', zhKey = 'zh', wordKey?: string): Pair[] {
  return readArray(value, field).map((item, index) => {
    /** 双语字段缺失时指出在源列表中的位置。 */
    const location = `${field}[${index + 1}]`
    const pair = readObject(item, location)
    /** 只有传入词头的有道例句才使用经过核对的修正规则。 */
    const en = readText(pair[enKey], `${location}.${enKey}`, wordKey === undefined)
    const zh = readText(pair[zhKey], `${location}.${zhKey}`, wordKey === undefined)
    if (wordKey !== undefined) {
      const repaired = repairSentence(wordKey, en, zh)
      if (repaired) return repaired
    }
    if (en && zh) return { en, zh }
    throw new Error(`${location}.${en ? zhKey : enKey} 不能为空`)
  })
}

/** 原始词本以对象包裹例句和短语列表，也允许整组缺省。 */
function readOriginalPairs(
  value: unknown,
  group: string,
  list: string,
  enKey: string,
  zhKey: string,
  wordKey?: string,
): Pair[] {
  if (value === undefined) return []
  return readPairs(readObject(value, group)[list], `${group}.${list}`, enKey, zhKey, wordKey)
}

/** 映射从外部导入的有道词本中的嵌套词义、发音、例句和短语。 */
function readOriginal(row: Record<string, unknown>, key: string): Omit<Word, 'key' | 'word'> {
  /** 词条的内容层包含原始释义和学习资料。 */
  const container = readObject(row.content, 'content')
  const entry = readObject(container.word, 'content.word')
  const details = readObject(entry.content, 'content.word.content')

  /** 按词本原次序保留每条中英文释义和词性。 */
  const translations = readArray(details.trans, 'trans').map((item, index) => {
    /** 每条释义独立校验，避免其他正常释义遮蔽坏数据。 */
    const location = `trans[${index + 1}]`
    const translation = readObject(item, location)
    const pos = readText(translation.pos, `${location}.pos`)
    const chinese = readText(translation.tranCn, `${location}.tranCn`, true)
    const english = readText(translation.tranOther, `${location}.tranOther`)
    return { chinese: pos ? `${pos}. ${chinese}` : chinese, english }
  })
  if (!translations.length) throw new Error('trans 至少需要一条中文释义')

  /** 个别词条以通用音标替代美式音标，英式音标单独保留。 */
  const us = readText(details.usphone, 'usphone')
  const generic = readText(details.phone, 'phone')
  const uk = readText(details.ukphone, 'ukphone')
  const mnemonic = details.remMethod === undefined
    ? ''
    : readText(readObject(details.remMethod, 'remMethod').val, 'remMethod.val', true)

  return {
    phonetic: us || generic || uk,
    uk,
    meaning: translations.map(translation => translation.chinese).join('\n'),
    sentences: readOriginalPairs(details.sentence, 'sentence', 'sentences', 'sContent', 'sCn', key),
    phrases: readOriginalPairs(details.phrase, 'phrase', 'phrases', 'pContent', 'pCn'),
    mnemonic,
    definition: translations.map(translation => translation.english).filter(Boolean).join('\n'),
  }
}

/** 校验由通用词本直接提供的词义和可选学习资料。 */
function readFlat(row: Record<string, unknown>): Omit<Word, 'key' | 'word'> {
  /** 仅在列表字段缺省时使用空数组。 */
  const { sentences = [], phrases = [] } = row
  return {
    phonetic: readText(row.phonetic, 'phonetic'),
    uk: readText(row.uk, 'uk'),
    meaning: readText(row.meaning, 'meaning', true),
    sentences: readPairs(sentences, 'sentences'),
    phrases: readPairs(phrases, 'phrases'),
    mnemonic: readText(row.mnemonic, 'mnemonic'),
    definition: readText(row.definition, 'definition'),
  }
}

/** 将两种词条结构归一化为任务使用的单词。 */
function readWord(value: unknown): Word {
  /** 源词头决定对应格式，规范化只用于键。 */
  const row = readObject(value, '词条')
  const original = row.headWord !== undefined
  const word = original ? readText(row.headWord, 'headWord', true) : readText(row.word, 'word', true)
  const key = word.toLowerCase()
  if (unsafeKeys.has(key)) throw new Error(`单词「${word}」是保留的对象键`)

  return { key, word, ...(original ? readOriginal(row, key) : readFlat(row)) }
}

/** 同一拼写共用一张复习卡，保留首次出现的顺序和拼写，合并其余词义及配套资料。 */
function mergeWord(first: Word, next: Word) {
  for (const field of ['meaning', 'definition', 'mnemonic'] as const) {
    /** 同一词义可能在两条记录中出现，按完整行去重并维持原次序。 */
    const lines = [...first[field].split('\n'), ...next[field].split('\n')]
    first[field] = [...new Set(lines.filter(Boolean))].join('\n')
  }
  first.phonetic ||= next.phonetic
  first.uk ||= next.uk
  for (const field of ['sentences', 'phrases'] as const) {
    for (const pair of next[field]) {
      if (!first[field].some(item => item.en === pair.en && item.zh === pair.zh)) {
        first[field].push(pair)
      }
    }
  }
}

/** 导入 JSONL 或 JSON 数组，按词头合并并一次报告所有词条错误。 */
export function parseBook(input: string): Word[] {
  /** 去除文件开头的 BOM，并保留 JSONL 相对于原文件的行号。 */
  const source = input.replace(/^\uFEFF/, '')
  const isArray = source.trimStart().startsWith('[')
  const rows = isArray
    ? readArray(readJson(source, 'JSON 数组格式无效'), '词本')
    : source.split(/\r\n?|\n/)

  /** 记录首个有效词条及全部导入错误，避免导入部分成功的词本。 */
  const words = new Map<string, Word>()
  const errors: string[] = []

  for (const [index, row] of rows.entries()) {
    /** JSONL 中的空白行没有词条，数组中的空字符串仍需校验。 */
    const line = !isArray && typeof row === 'string' ? row : undefined
    if (line !== undefined && !line.trim()) continue

    try {
      /** 验证完整词条后去重，避免把无效的重复词条隐藏起来。 */
      const word = readWord(line === undefined ? row : readJson(line, 'JSON 格式无效'))
      const first = words.get(word.key)
      if (first) mergeWord(first, word)
      else words.set(word.key, word)
    } catch (error) {
      /** 错误指向文件行号或数组内从一开始计数的词条位置。 */
      const location = isArray ? `第 ${index + 1} 项` : `第 ${index + 1} 行`
      const reason = error instanceof Error ? error.message : String(error)
      errors.push(`${location}：${reason}`)
    }
  }

  if (errors.length) throw new Error(`词本包含 ${errors.length} 条无效记录：\n${errors.join('\n')}`)
  if (!words.size) throw new Error('词本没有可导入的单词')
  return [...words.values()]
}
