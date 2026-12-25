import { describe, expect, it } from 'vitest'
import { filterBooks, type BookInfo } from './books'

/** 同一分类中包含不同考试，另一本书用于覆盖标签搜索和分类交集。 */
const catalog: BookInfo[] = [
  { id: 'CET4_3', title: '四级英语词汇（正序版）', category: '四六级', tags: [], count: 10 },
  { id: 'CET6luan_1', title: '六级真题核心词', category: '四六级', tags: [], count: 10 },
  { id: 'Level4luan_1', title: '专四真题高频词', category: '专四专八', tags: [], count: 10 },
  { id: 'Level8luan_1', title: '专八真题高频词', category: '专四专八', tags: [], count: 10 },
  { id: 'TOEFL_3', title: 'TOEFL词汇', category: '出国', tags: ['新东方'], count: 10 },
]

describe('filterBooks', () => {
  it.each([
    ['四级', ['CET4_3']],
    ['六级', ['CET6luan_1']],
    ['四六级', ['CET4_3', 'CET6luan_1']],
    ['专四', ['Level4luan_1']],
    ['专八', ['Level8luan_1']],
    ['专四专八', ['Level4luan_1', 'Level8luan_1']],
    ['英语四级', ['CET4_3']],
    ['大学英语六级', ['CET6luan_1']],
    [' TEM8 ', ['Level8luan_1']],
    ['托福', ['TOEFL_3']],
    [' toefl ', ['TOEFL_3']],
    ['新东方', ['TOEFL_3']],
    ['不存在的考试', []],
  ])('搜索 %s 时返回对应的词书', (query, ids) => {
    expect(filterBooks(catalog, '全部', query).map(book => book.id)).toEqual(ids)
  })

  it('应用分类和搜索的交集并保留目录顺序', () => {
    expect(filterBooks(catalog, '四六级', '托福')).toEqual([])
    expect(filterBooks(catalog, '四六级', '   ')).toEqual(catalog.slice(0, 2))
  })
})
