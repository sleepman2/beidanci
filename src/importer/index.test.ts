import { readFileSync } from 'node:fs'
import { describe, expect, it } from 'vitest'
import { parseBook } from './index'

/** 历史示例仅作为通用格式的回归样本。 */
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

/** 构造保持原始词头和例句顺序的有道输入。 */
function originalWithSentences(headWord: string, ...pairs: [string, string][]) {
  return {
    headWord,
    content: { word: { content: {
      trans: [{ tranCn: '示例释义' }],
      sentence: { sentences: pairs.map(([sContent, sCn]) => ({ sContent, sCn })) },
    } } },
  }
}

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

  it('支持通用格式，按规范化键合并释义并保留首次拼写', () => {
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
          meaning: '原始释义；另一层含义 🐈\n重复词条的释义',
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
      { word: 'cat', meaning: '猫' },
    ]
    expect(() => parseBook(JSON.stringify(book))).toThrow(
      /2 条无效记录[\s\S]*第 1 项：.*__proto__.*[\s\S]*第 2 项：.*Constructor/,
    )
  })

  it('保留 prototype，合并不同词义并去除重复的例句', () => {
    /** 相同例句来自两条大小写不同的记录。 */
    const pair = { en: 'The prototype works.', zh: '原型可以使用了。' }
    const words = parseBook(JSON.stringify([
      { word: 'prototype', meaning: '原型', sentences: [pair] },
      { word: 'Prototype', meaning: '原型\n样机', sentences: [pair], uk: 'ˈprəʊtətaɪp' },
    ]))
    expect(words).toMatchObject([{ key: 'prototype', meaning: '原型\n样机', sentences: [pair], uk: 'ˈprəʊtətaɪp' }])
  })

  it('补齐有道词本的缺译短语和缺失英文，保留已有双语对并拒绝未知残缺项', () => {
    /** 已有的译文优先于补全表中的扩写内容。 */
    const stainless = originalWithSentences(' Stainless ', ['stainless steel', ' '], ['stainless steel', '不锈钢'])
    const fish = originalWithSentences('fish', ['', '白葡萄酒一般配鱼。'])
    const [first, second] = parseBook(JSON.stringify([stainless, fish]))
    expect(first.sentences).toEqual([
      { en: 'The sink is made of stainless steel.', zh: '这个水槽是不锈钢做的。' },
      { en: 'stainless steel', zh: '不锈钢' },
    ])
    expect(second.sentences).toEqual([{ en: 'White wine is usually served with fish.', zh: '白葡萄酒一般配鱼。' }])
    stainless.content.word.content.sentence.sentences.push({ sContent: 'Other text.', sCn: '' })
    expect(() => parseBook(JSON.stringify(stainless))).toThrow('sentence.sentences[3].sCn 不能为空')
  })

  it('同样的残缺原文出现在其他词头或另一语言栏时保持导入错误', () => {
    const inputs = [
      originalWithSentences('harbor', ['stainless steel', '']),
      originalWithSentences('stainless', ['', 'stainless steel']),
    ]
    expect(() => parseBook(JSON.stringify(inputs))).toThrow(
      /第 1 项：sentence.sentences\[1\]\.sCn 不能为空[\s\S]*第 2 项：sentence.sentences\[1\]\.sContent 不能为空/,
    )
  })

  it.each([
    ['silver', '…埋着15万美元银币的地下室。', '...the basement where $150,000 in silver was buried.',
      '...the basement where $150,000 in silver was buried.', '…埋着15万美元银币的地下室。'],
    ['theme', '中文例句：你们的家庭作业是就污染问题写一篇两页的作文。',
      '英文例句：Your homework is to write a two-page theme on pollution.',
      'Your homework is to write a two-page theme on pollution.', '你们的家庭作业是就污染问题写一篇两页的作文。'],
    ['litre', '一瓶一升装的葡萄酒', 'a litre bottle of wine', 'a litre bottle of wine', '一瓶一升装的葡萄酒'],
    ['gesture', '萨拉用拳头做了个威胁的手势。', 'Sarah made a menacing gesture with her fist.',
      'Sarah made a menacing gesture with her fist.', '萨拉用拳头做了个威胁的手势。'],
    ['honourable', '长期而光荣的从政生涯', '长期而光荣的从政生涯',
      'a long and honourable career in politics', '长期而光荣的从政生涯'],
    ['else', '中文例句：我还有其他事情要谈一谈。', '英文例句：There’s something else I’d like to talk about as well.',
      'There’s something else I’d like to talk about as well.', '我还有其他事情要谈一谈。'],
  ])('只修正 %s 的已确认双语例句', (word, sourceEn, sourceZh, en, zh) => {
    const original = originalWithSentences(word, [sourceEn, sourceZh])
    const anotherWord = originalWithSentences('other', [sourceEn, sourceZh])
    const anotherSentence = originalWithSentences(word, [en, '另一句译文'])
    const [corrected, unchanged] = parseBook(JSON.stringify([original, anotherWord, anotherSentence]))
    expect(corrected.sentences).toEqual([{ en, zh }, { en, zh: '另一句译文' }])
    expect(unchanged.sentences).toEqual([{ en: sourceEn, zh: sourceZh }])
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
