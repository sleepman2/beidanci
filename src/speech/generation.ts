import { invoke } from '@tauri-apps/api/core'

/** 后端返回的语音设置，前端无需读取密钥。 */
export interface Preferences {
  /** 已规范化的服务地址。 */
  baseUrl: string
  /** 保存的音色 ID。 */
  voice: string
  /** 单词语速。 */
  wordSpeed: number
  /** 例句语速。 */
  sentenceSpeed: number
  /** 自动播放单词。 */
  autoWord: boolean
  /** 自动播放例句。 */
  autoSentence: boolean
  /** 服务是否关联了凭据。 */
  hasKey: boolean
}

/** 学习页请求的发音内容。 */
export interface Utterance {
  /** 去掉首尾空白后用于合成。 */
  text: string
  /** 选用对应的语速和自动播放开关。 */
  kind: 'word' | 'sentence'
}

/** 仅当前播放意图等待结果，后台任务无需创建额外的等待者。 */
interface Demand extends Utterance {
  /** 合成身份与后台窗口共用。 */
  key: string
  /** 只在网络名额不足时额外查一次本地缓存。 */
  checked: boolean
  /** 只为仍然有效的点播重试一次。 */
  retried: boolean
  /** 被替换时立即结束等待。 */
  resolve: (audio?: ArrayBuffer) => void
  /** 仅向当前播放报告合成错误。 */
  reject: (reason: unknown) => void
}

/** 最多两路网络合成，纯后台只占一路。只查本地缓存时允许绕过此上限。 */
const MAX_ACTIVE = 2
/** 已发出的工作在切题后仍计入并发限制。 */
const active = new Set<string>()
/** 最近一次提交的学习窗口，设置变更时重新计算身份。 */
let windowItems: Utterance[] = []
/** 保留窗口内已尝试的键，避免每移一题都重查重叠部分。 */
let attempted = new Set<string>()
/** 按学习顺序去重的后台需求。 */
let upcoming = new Map<string, Utterance>()
/** 收到托盘隐藏事件后暂停派发。 */
let visible = true
/** 当前需要出声的内容，可直接接管同键在途任务。 */
let current: Demand | undefined
/** 服务、音色或凭据更换时隔离旧请求，语速直接参与键计算。 */
let revision = 0
/** 当前生效的设置，学习页首次使用时按需读取。 */
let saved: Preferences | undefined
/** 合并首次预取与播放的设置读取。 */
let loading: Promise<Preferences> | undefined
/** 发生限流时统一等待服务指定的恢复时间。 */
let resumeAt = 0
/** 冷却到期后只放行一路，成功后恢复正常并发。 */
let recovering = false
/** 所有等待任务共用一个唤醒定时器。 */
let wake: ReturnType<typeof setTimeout> | undefined

/** 将设置读取失败留给下一次操作重试，保存成功的设置优先于旧读取。 */
export async function preferences(): Promise<Preferences> {
  if (saved) return saved
  loading ??= invoke<Preferences>('get_speech')
  try {
    const result = await loading
    saved ??= result
    return saved
  } finally {
    loading = undefined
  }
}

/** 相同文本和实际语速即使来自不同按钮也共享一次合成。 */
function identity(item: Utterance): string {
  const speed = item.kind === 'word' ? saved?.wordSpeed : saved?.sentenceSpeed
  return JSON.stringify([revision, speed, item.text])
}

/** 先撤销失效的请求，再用新配置重排窗口，避免旧点播被发给新地址。 */
export function updatePreferences(next: Preferences, keyChanged: boolean, kind?: Utterance['kind']): boolean {
  const changed = keyChanged || saved?.baseUrl !== next.baseUrl || saved.voice !== next.voice
  const speedChanged = kind === 'word'
    ? saved?.wordSpeed !== next.wordSpeed
    : saved?.sentenceSpeed !== next.sentenceSpeed
  if (changed) {
    revision++
    clearTimeout(wake)
    resumeAt = 0
    recovering = false
  }
  if (changed || speedChanged) cancelDemand()
  saved = { ...next }
  rebuild()
  return changed || speedChanged
}

/** 窗口滑动时丢弃已离开窗口的排队项，保留仍然需要的在途任务。 */
function rebuild(): void {
  upcoming = new Map()
  if (saved?.baseUrl) {
    for (const item of windowItems) {
      const text = item.text.trim()
      if (!text) continue
      const input = { ...item, text }
      upcoming.set(identity(input), input)
    }
  }
  attempted = new Set([...attempted].filter(key => upcoming.has(key)))
  dispatch()
}

/** 设置读取完成时总是使用最新窗口，退出学习时立即清空。 */
export function preload(items: Utterance[]): void {
  windowItems = items
  if (!saved && items.length) {
    void preferences().then(rebuild, () => {})
    return
  }
  rebuild()
}

/** 隐藏只暂停后台派发，恢复时继续最新窗口。 */
export function setStudyVisible(value: boolean): void {
  visible = value
  dispatch()
}

/** 撤回播放需求，已经发出的合成仍可填充缓存。 */
export function cancelDemand(): void {
  current?.resolve()
  current = undefined
  if (!visible || !upcoming.size) clearTimeout(wake)
}

/** 前台通过同一个键提升排队任务或等待已发出的任务。 */
export function generate(item: Utterance): Promise<ArrayBuffer | undefined> {
  return new Promise((resolve, reject) => {
    current = { ...item, key: identity(item), checked: false, retried: false, resolve, reject }
    dispatch()
  })
}

/** 网络繁忙时也能即时播放已有缓存，查找期间同键不会发起合成。 */
async function lookup(demand: Demand): Promise<void> {
  const { text, kind, key } = demand
  active.add(key)
  try {
    const bytes = await invoke<ArrayBuffer>('synthesize', { text, kind, automatic: false, cacheOnly: true })
    if (bytes.byteLength && upcoming.has(key)) attempted.add(key)
    if (current?.key === key) {
      current.checked = true
      if (bytes.byteLength) {
        current.resolve(bytes)
        current = undefined
      }
    }
  } catch (error) {
    if (current?.key === key) {
      current.reject(error)
      current = undefined
    }
  } finally {
    active.delete(key)
    dispatch()
  }
}

/** 先处理当前项，再按窗口顺序填补一个后台名额。 */
function dispatch(): void {
  const delay = resumeAt - Date.now()
  const capacity = recovering ? 1 : MAX_ACTIVE
  if (current && !active.has(current.key)) {
    if (delay <= 0 && active.size < capacity) {
      void run(current.key, current)
    } else if (!current.checked) {
      void lookup(current)
    }
  }
  if (delay > 0) {
    clearTimeout(wake)
    if (current || (visible && upcoming.size)) {
      wake = setTimeout(dispatch, Math.min(delay, 2_147_483_647))
    }
    return
  }
  // 点播接管原来的后台请求时，空出的名额可继续准备下一项。
  const backgroundBusy = active.size > 0 && (!current || !active.has(current.key))
  if (!visible || active.size >= capacity || backgroundBusy) return
  for (const [key, item] of upcoming) {
    if (attempted.has(key) || active.has(key)) continue
    void run(key, item)
    break
  }
}

/** Retry-After 可以是秒数或 HTTP 日期。无法解析时等待一秒再试。 */
function retryTime(value: string): number {
  const now = Date.now()
  if (/^\d+$/.test(value)) return now + Number(value) * 1000
  const date = Date.parse(value)
  return Number.isFinite(date) ? Math.max(now, date) : now + 1000
}

/** 完成时按最新需求交付结果，限流期间暂停整个服务的后续请求。 */
async function run(key: string, item: Utterance): Promise<void> {
  active.add(key)
  const { text, kind } = item
  try {
    const bytes = await invoke<ArrayBuffer>('synthesize', { text, kind, automatic: false })
    if (key === identity(item) && Date.now() >= resumeAt) recovering = false
    if (current?.key === key) {
      current.resolve(bytes)
      current = undefined
    }
  } catch (error) {
    const rate = typeof error === 'string' && /^429:(.+):([^:]+)$/.exec(error)
    if (rate && key === identity(item)) {
      recovering = true
      resumeAt = Math.max(resumeAt, retryTime(rate[1]))
      if (current?.key === key && !current.retried) {
        current.retried = true
        current.checked = true
        return
      }
    }
    if (current?.key === key) {
      current.reject(rate ? rate[2] : error)
      current = undefined
    }
  } finally {
    if (upcoming.has(key)) attempted.add(key)
    active.delete(key)
    dispatch()
  }
}
