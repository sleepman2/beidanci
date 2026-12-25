/** 选择页只加载目录，正文按唯一标识单独读取。 */
export interface BookInfo {
  /** 上游词本标识，同时用于定位构建产物。 */
  id: string
  /** 任务默认名称。 */
  title: string
  /** 学段或考试类型。 */
  category: string
  /** 版本和考试标签。 */
  tags: string[]
  /** 同一词头合并后的实际可学习词数。 */
  count: number
}

/** Vite 在构建时注入当前版本实际包含的目录。 */
declare const __BUILTIN_BOOKS__: BookInfo[]

/** 精简版使用空目录，首页和任务编辑器由同一份数据决定入口是否可用。 */
export const books = __BUILTIN_BOOKS__

/** 常用考试称呼映射到词书编号前缀，跨教材版本返回同一考试的词书。 */
const examAliases = new Map([
  ['英语四级', 'cet4'],
  ['大学英语四级', 'cet4'],
  ['英语六级', 'cet6'],
  ['大学英语六级', 'cet6'],
  ['tem4', 'level4'],
  ['tem8', 'level8'],
  ['雅思', 'ielts'],
  ['托福', 'toefl'],
])

/** 分类按全称匹配，避免「六级」和「专八」吸入同分类的其他考试。 */
export function filterBooks(catalog: readonly BookInfo[], category: string, query: string): BookInfo[] {
  const term = query.trim().toLowerCase()
  const alias = examAliases.get(term)
  return catalog.filter(book =>
    (category === '全部' || book.category === category) &&
    (book.category.toLowerCase() === term ||
      (alias && book.id.toLowerCase().startsWith(alias)) ||
      [book.title, book.id, ...book.tags].some(text => text.toLowerCase().includes(term))),
  )
}
