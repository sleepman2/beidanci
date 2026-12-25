import { readFileSync } from 'node:fs'
import { describe, expect, it } from 'vitest'
import { parseBook } from './index'

/** 读取与公开版本一起打包的原创示例，验证首页入口引用的真实数据。 */
const exampleBook = readFileSync(new URL('../assets/example-book.json', import.meta.url), 'utf8')

/** 使用原创词条测试有道词本的嵌套格式，覆盖多条释义和音标回退。 */
const nestedBook = [
  {
    headWord: 'Parcel',
    content: {
      word: {
        content: {
          usphone: 'ˈpɑrsəl',
          phone: 'ˈpɑsəl',
          ukphone: 'ˈpɑːsəl',
          trans: [
            { pos: 'n', tranCn: '包裹', tranOther: 'a wrapped item ready for delivery' },
            { pos: 'v', tranCn: '分成小份', tranOther: 'to split something into portions' },
          ],
          sentence: { sentences: [{ sContent: 'Nora left a parcel by the gate.', sCn: '诺拉把一个包裹留在门边。' }] },
          phrase: { phrases: [{ pContent: 'a heavy parcel', pCn: '一个沉重的包裹' }] },
          remMethod: { val: '看到 parcel，想起门边等待签收的包裹' },
        },
      },
    },
  },
  {
    headWord: 'Moss',
    content: { word: { content: { phone: 'mɔs', ukphone: 'mɒs', trans: [{ tranCn: '苔藓' }] } } },
  },
  {
    headWord: 'Glade',
    content: { word: { content: { ukphone: 'ɡleɪd', trans: [{ tranCn: '林间空地' }] } } },
  },
]

describe('parseBook', () => {
  it('导入完整示例词本并保留首尾词条和例句', () => {
    const words = parseBook(exampleBook)
    expect(words).toHaveLength(20)
    expect(words[0]).toMatchObject({
      key: 'harbor',
      word: 'harbor',
      sentences: [{ en: 'We watched the fog lift over the harbor.', zh: '我们看着港湾上空的雾渐渐散去。' }],
    })
    expect(words.at(-1)?.word).toBe('dusk')
  })

  it('导入有道格式，保留释义和学习资料并回退到可用音标', () => {
    const words = parseBook(nestedBook.map(item => JSON.stringify(item)).join('\n'))
    expect(words[0]).toEqual({
      key: 'parcel',
      word: 'Parcel',
      phonetic: 'ˈpɑrsəl',
      uk: 'ˈpɑːsəl',
      meaning: 'n. 包裹\nv. 分成小份',
      sentences: [{ en: 'Nora left a parcel by the gate.', zh: '诺拉把一个包裹留在门边。' }],
      phrases: [{ en: 'a heavy parcel', zh: '一个沉重的包裹' }],
      mnemonic: '看到 parcel，想起门边等待签收的包裹',
      definition: 'a wrapped item ready for delivery\nto split something into portions',
    })
    expect(words[1]).toEqual({
      key: 'moss',
      word: 'Moss',
      meaning: '苔藓',
      phonetic: 'mɔs',
      uk: 'mɒs',
      sentences: [],
      phrases: [],
      mnemonic: '',
      definition: '',
    })
    expect(words[2]).toMatchObject({ word: 'Glade', phonetic: 'ɡleɪd', uk: 'ɡleɪd' })
  })

  it('接受带有文件 BOM 的有道词本 JSON 数组', () => {
    const jsonl = nestedBook.map(item => JSON.stringify(item)).join('\n')
    expect(parseBook(`\uFEFF${JSON.stringify(nestedBook)}`)).toEqual(parseBook(jsonl))
  })

  it('支持通用格式，按规范化键保留首个词条和原拼写', () => {
    /** 使用同键的不同拼写和释义，验证去重没有覆盖首条。 */
    const book = [
      {
        word: '  Café’s 🐈!  ',
        meaning: '  原始释义；另一层含义 🐈  ',
        phonetic: 'kæˈfeɪ',
        uk: 'ˈkæfeɪ',
        sentences: [{ en: 'A cat’s here! 🐈', zh: '猫在这里！🐈' }],
        phrases: [{ en: 'cat café', zh: '猫咖啡馆' }],
        mnemonic: '联想 café 和 🐈',
        definition: 'a place to drink coffee',
      },
      { word: 'CAFÉ’S 🐈!', meaning: '重复词条的释义' },
      { word: 'x-ray', meaning: 'X 射线' },
    ]
    expect(parseBook(`\uFEFF\r\n${book.map(item => JSON.stringify(item)).join('\r\n\r\n')}\r\n`))
      .toEqual([
        {
          key: 'café’s 🐈!',
          word: 'Café’s 🐈!',
          meaning: '原始释义；另一层含义 🐈',
          phonetic: 'kæˈfeɪ',
          uk: 'ˈkæfeɪ',
          sentences: [{ en: 'A cat’s here! 🐈', zh: '猫在这里！🐈' }],
          phrases: [{ en: 'cat café', zh: '猫咖啡馆' }],
          mnemonic: '联想 café 和 🐈',
          definition: 'a place to drink coffee',
        },
        {
          key: 'x-ray',
          word: 'x-ray',
          meaning: 'X 射线',
          phonetic: '',
          uk: '',
          sentences: [],
          phrases: [],
          mnemonic: '',
          definition: '',
        },
      ])
    expect(parseBook(JSON.stringify(book))).toEqual(parseBook(book.map(item => JSON.stringify(item)).join('\n')))
  })

  it('一次报告 JSONL 中的语法错误和无效重复行，保留文件行号', () => {
    /** 空行和 BOM 都应保留其后的实际文件行号。 */
    const book = '\uFEFF{"word":"Bat","meaning":"蝙蝠"}\r\n\r\n{"word":\r\n{"word":"bat","meaning":" "}'
    expect(() => parseBook(book)).toThrow(
      /2 条无效记录[\s\S]*第 3 行：JSON 格式无效[\s\S]*第 4 行：meaning 不能为空/,
    )
  })

  it('拒绝保留的对象键，并报告数组内各条记录的位置', () => {
    /** 大小写和首尾空白在保留键检查之前统一处理。 */
    const book = [
      { word: '  __proto__  ', meaning: '条目一' },
      { word: 'Constructor', meaning: '条目二' },
      { word: 'prototype', meaning: '条目三' },
      { word: 'cat', meaning: '猫' },
    ]
    expect(() => parseBook(JSON.stringify(book))).toThrow(
      /3 条无效记录[\s\S]*第 1 项：.*__proto__.*[\s\S]*第 2 项：.*Constructor.*[\s\S]*第 3 项：.*prototype/,
    )
  })

  it('定位结构错误的字段，拒绝将无效值当作缺省值', () => {
    /** 覆盖通用词本和原始词本各自的嵌套校验。 */
    const book = [
      { word: 'apple', meaning: '苹果', phonetic: 123 },
      { word: 'book', meaning: '书', sentences: [{ en: 'Read a book.' }] },
      { word: 'cat', meaning: '猫', phrases: null },
      { headWord: 'dog', content: { word: { content: { trans: [{ tranCn: '狗', tranOther: false }] } } } },
    ]
    expect(() => parseBook(JSON.stringify(book))).toThrow(
      /第 1 项：phonetic 必须是字符串[\s\S]*第 2 项：sentences\[1\]\.zh 必须是字符串[\s\S]*第 3 项：phrases 必须是数组[\s\S]*第 4 项：trans\[1\]\.tranOther 必须是字符串/,
    )
  })

  it('报告空词本和损坏的 JSON 数组', () => {
    expect(() => parseBook('\uFEFF \r\n')).toThrow('词本没有可导入的单词')
    expect(() => parseBook('[]')).toThrow('词本没有可导入的单词')
    expect(() => parseBook('[{"word":"cat","meaning":"猫"},]')).toThrow('JSON 数组格式无效')
  })
})
