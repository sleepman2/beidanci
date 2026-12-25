import { readFileSync } from 'node:fs'
import { strFromU8, unzipSync } from 'fflate'
import type { Plugin } from 'vite'
import { parseBook } from '../src/importer'
import type { BookInfo } from '../src/tasks/books'

/** 上游 ID 比标签更完整，例如正序版四级词本仅标有“有道”。 */
const categories = [
  ['小学', /XiaoXue/],
  ['初中', /ChuZhong/],
  ['高中', /GaoZhong/],
  ['四六级', /^CET/],
  ['考研', /^KaoYan/],
  ['专四专八', /^Level/],
  ['出国', /^(IELTS|TOEFL|GRE|GMAT|SAT)/],
  ['商务', /^BEC/],
] as const

/** 中文只出现在英文侧，或英文侧只有汉字文本时，提示核对上游例句。 */
function validateSentences(id: string, words: ReturnType<typeof parseBook>) {
  const han = /\p{Script=Han}/u
  const latin = /\p{Script=Latin}/u
  for (const word of words) {
    for (const { en, zh } of word.sentences) {
      if (han.test(en) && (!latin.test(en) || !han.test(zh))) {
        throw new Error(`内置词本 ${id} 的「${word.word}」例句语言方向异常：${en}`)
      }
    }
  }
}

/** 主分支和指定提交的 GitHub 压缩包根目录不同，按目录文件定位书目。 */
function prepareBooks() {
  const archive = unzipSync(readFileSync('reference/dict-master.zip'))
  const index = Object.keys(archive).find(path => /^[^/]+\/bookLists\.txt$/.test(path))
  if (!index) throw new Error('词库压缩包缺少 bookLists.txt')
  const folder = index.slice(0, index.lastIndexOf('/')) + '/book/'
  const entries = JSON.parse(strFromU8(archive[index])).data?.normalBooksInfo
  const files = new Set(Object.keys(archive).filter(path => path.startsWith(folder) && path.endsWith('.zip')))
  /** 目录随界面发布，词本正文各自保存为可独立读取的文件。 */
  const catalog: BookInfo[] = []
  const assets = new Map<string, string>()
  if (!Array.isArray(entries) || entries.length !== 81 || files.size !== entries.length) {
    throw new Error('完整版需要 kajweb/dict 的完整目录和 81 个词本压缩包')
  }

  for (const entry of entries) {
    const { id, title, offlinedata, tags } = entry
    const path = folder + offlinedata.split('/').pop()
    const file = 'books/' + id + '.json'
    // 每份压缩包与目录项一一对应，防止缺书或重复收录时仍产出完整版。
    if (!/^[A-Za-z0-9_]+$/.test(id) || !title.trim() || !files.delete(path) || assets.has(file)) {
      throw new Error('词库目录缺失或重复：' + id)
    }
    const raw = unzipSync(archive[path])[id + '.json']
    if (!raw) throw new Error('词本文件缺失：' + id)
    /** 与手动导入使用同一校验、补全和合并规则。 */
    const words = parseBook(strFromU8(raw))
    validateSentences(id, words)
    const category = categories.find(([, pattern]) => pattern.test(id))?.[0] ?? '其他'
    catalog.push({
      id, title, category, count: words.length,
      tags: tags.map((tag: { tagName: string }) => tag.tagName).filter((name: string) => name !== category),
    })
    assets.set(file, JSON.stringify(words))
  }
  return { catalog, assets }
}

/** 开发服务器和正式构建使用同一份词库，资源直接交给 Tauri 嵌入单文件程序。 */
export function bookPlugin(): Plugin {
  const { catalog, assets } = prepareBooks()
  return {
    name: 'builtin-books',
    config() {
      return { define: { __BUILTIN_BOOKS__: JSON.stringify(catalog) } }
    },
    configureServer(server) {
      server.middlewares.use((request, response, next) => {
        const text = assets.get(request.url?.slice(1) ?? '')
        if (!text) return next()
        response.setHeader('Content-Type', 'application/json; charset=utf-8')
        response.end(text)
      })
    },
    generateBundle() {
      for (const [fileName, source] of assets) {
        this.emitFile({ type: 'asset', fileName, source })
      }
    },
  }
}
