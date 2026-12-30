import { invoke } from '@tauri-apps/api/core'
import type { Word } from '../model'

/** 已支持的发音模式，未知的已保存值需重新选择。 */
export type Engine = 'local' | 'online'

/** 后端报告的本地语音组件状态。 */
export type PackStatus = 'ready' | 'missing' | 'damaged' | 'incompatible' | 'unsupported'

/** 用于回显的轻量包信息，读取时不创建模型会话。 */
export interface LocalPack {
  /** 包能否使用及不可用原因。 */
  status: PackStatus
  /** 当前发行的语音包版本。 */
  version: string | null
  /** 校验清单所报告的实际占用。 */
  bytes: number | null
  /** 包内已校验的声线。 */
  voices: string[]
}

export interface Preferences {
  /** 服务地址为空时不派发在线请求。 */
  baseUrl: string
  /** 在线服务使用的英语音色。 */
  voice: string
  /** 单词和例句的语速分别参与音频身份。 */
  wordSpeed: number
  /** 例句语速。 */
  sentenceSpeed: number
  /** 英文词头可见后是否自动播放。 */
  autoWord: boolean
  /** 英文例句可见后是否自动播放。 */
  autoSentence: boolean
  /** 仅表示有已保存密钥引用，不传回密钥。 */
  hasKey: boolean
  /** 新版返回已保存模式，旧版省略时沿用在线行为。 */
  engine?: string
  /** 与在线音色独立保存的本地声线。 */
  localVoice?: string
  /** 是否在学习中预取本地语音。 */
  localPreload?: boolean
  /** 当前语音包状态。 */
  localPack?: LocalPack
  /** 后端版本用于阻止过期请求在新配置上派发。 */
  revision?: number
}

export interface Utterance {
  /** 当前要读的原文，不混入释义。 */
  text: string
  /** 按单词或例句选择对应语速。 */
  kind: 'word' | 'sentence'
  /** 仅用于本地词头读音消歧。 */
  pronunciationHint?: string
}

/** 切题时保留题位，缺词条的题仍占用预取窗口。 */
type Position = Pick<Word, 'word' | 'phonetic' | 'sentences'> | undefined

/** 当前只等待一个可出声的请求，失效后不再交付给播放器。 */
interface Demand extends Utterance {
  /** 按实际音频参数计算的合成身份。 */
  key: string
  /** 已在拥塞或限流时查过缓存。 */
  checked: boolean
  /** 在线限流后最多重试一次。 */
  retried: boolean
  /** 向仍有效的播放器交付音频，取消时不传音频。 */
  resolve: (bytes?: ArrayBuffer) => void
  /** 只向仍有效的需求报告错误。 */
  reject: (error: unknown) => void
}

/** 在线窗口准备当前及后四题。 */
export const PRELOAD_POSITIONS = 5
/** 本地优先准备当前及下一题。 */
const LOCAL_PRELOAD_POSITIONS = 2
/** 已发出的工作按引擎计入并发，查缓存不占名额。 */
const active = new Map<string, Engine>()
/** 只查缓存的请求可以在引擎忙时完成，同键查询只发一次。 */
const lookups = new Set<string>()
/** 最近一次提交的学习窗口，设置变更时按题位重新展开。 */
let windowPositions: Position[] = []
/** 保留窗口内已尝试的键，避免每移一题都重查重叠部分。 */
let attempted = new Set<string>()
/** 按优先级和学习顺序去重的后台需求。 */
let upcoming = new Map<string, Utterance>()
/** 收到托盘隐藏事件后暂停后台派发和新的自动播放。 */
export let studyVisible = true
/** 播放器仍等待或播放时，保留本地例句的后台名额。 */
let foreground = false
/** 前台结束后让连播先派发，再补本地后台例句。 */
let idle: ReturnType<typeof setTimeout> | undefined
/** 当前需要出声的内容，可直接接管同键在途任务。 */
let current: Demand | undefined
/** 引擎或音频身份变化时隔离旧任务，语速直接参与键计算。 */
let revision = 0
/** 当前生效的设置，学习页首次使用时按需读取。 */
let saved: Preferences | undefined
/** 合并首次预取与播放的设置读取。 */
let loading: Promise<Preferences> | undefined
/** 发生在线限流时等待服务指定的恢复时间。 */
let resumeAt = 0
/** 冷却到期后只放行一路，成功后恢复正常并发。 */
let recovering = false
/** 所有在线等待任务共用一个唤醒定时器。 */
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

/** 兼容旧接口缺失模式字段，显式未知值保留为不可派发。 */
export function engineOf(settings: Preferences): Engine | undefined {
  if (settings.engine === undefined || settings.engine === 'online') return 'online'
  if (settings.engine === 'local') return 'local'
}

/** 统一设置页和点播的本地安装提示。 */
const PACK_INSTALL_HELP = '请重新安装当前平台的拾词发布包。使用便携版时请重新解压完整 ZIP，然后重启拾词。'

/** 为本地组件的不可用状态提供恢复指引。 */
export function packError(status?: PackStatus): string {
  if (status === 'unsupported') return '当前平台不支持本地语音，请在发音设置中选择高级在线语音。'
  if (status === 'damaged') return '本地语音组件损坏。' + PACK_INSTALL_HELP
  if (status === 'incompatible') return '本地语音组件与当前版本或架构不匹配。' + PACK_INSTALL_HELP
  return '缺少本地语音组件。' + PACK_INSTALL_HELP
}

/** 点播和预取共享可派发条件，离线异常始终停留在离线模式。 */
export function unavailable(settings: Preferences): string | undefined {
  switch (engineOf(settings)) {
    case 'local':
      return settings.localPack?.status === 'ready' ? undefined : packError(settings.localPack?.status)
    case 'online':
      return settings.baseUrl ? undefined : '请在发音设置中配置在线服务，或选择本地语音。'
    default:
      return '发音模式无法识别，请在发音设置中重新选择并保存。'
  }
}

/** 仅为本地单词传递音标，在线继续复用原有文本和语速键。 */
function localHint(item: Utterance, settings: Preferences): string | undefined {
  return engineOf(settings) === 'local' && item.kind === 'word'
    ? item.pronunciationHint?.trim() || undefined
    : undefined
}

/** 同一音频身份可跨预取和点播，共用同一次合成。 */
function identity(item: Utterance, settings: Preferences): string {
  const speed = item.kind === 'word' ? settings.wordSpeed : settings.sentenceSpeed
  return JSON.stringify([revision, speed, item.text, localHint(item, settings)])
}

/** 保存后撤销受影响的需求，再按最新设置重排队列。 */
export function updatePreferences(next: Preferences, keyChanged: boolean, kind?: Utterance['kind'], automatic = false): boolean {
  const engine = engineOf(next)
  const modeChanged = saved && engineOf(saved) !== engine
  const changed = !saved || modeChanged || (engine === 'local'
    ? saved.localVoice !== next.localVoice || saved.localPack?.version !== next.localPack?.version ||
      saved.localPack?.status !== next.localPack?.status || saved.localPack?.bytes !== next.localPack?.bytes
    : keyChanged || saved.baseUrl !== next.baseUrl || saved.voice !== next.voice || saved.hasKey !== next.hasKey)
  const speedChanged = kind === 'word'
    ? saved?.wordSpeed !== next.wordSpeed
    : kind === 'sentence' && saved?.sentenceSpeed !== next.sentenceSpeed
  const disabled = automatic && (kind === 'word' ? !next.autoWord : !next.autoSentence)
  const canceled = Boolean(changed || speedChanged || disabled)
  if (changed) {
    revision++
    clearTimeout(wake)
    resumeAt = 0
    recovering = false
  }
  // 切换到在线服务后，不把旧模式尚未派发的文本自动发给服务。
  if (modeChanged && engine === 'online') windowPositions = []
  if (canceled) cancelDemand()
  if (current && saved?.revision !== next.revision) current.checked = false
  saved = next
  rebuild()
  return canceled
}

/** 窗口先按题位截断，再按单词、首句的顺序去重。 */
function rebuild(): void {
  upcoming = new Map()
  const settings = saved
  if (settings && !unavailable(settings)) {
    const local = engineOf(settings) === 'local'
    if (!local || settings.localPreload !== false) {
      const positions = windowPositions.slice(0, local ? LOCAL_PRELOAD_POSITIONS : PRELOAD_POSITIONS)
      const items: Utterance[] = []
      // 在线保留每题先词后句的顺序。本地会话串行，先准备短词再合成例句。
      const sentences: Utterance[] = []
      for (const entry of positions) {
        if (!entry) continue
        const text = entry.word.trim()
        if (text) items.push({ text, kind: 'word', pronunciationHint: entry.phonetic })
        const first = entry.sentences.find(sentence => sentence.en.trim())
        if (first) (local ? sentences : items).push({ text: first.en.trim(), kind: 'sentence' })
      }
      for (const item of items.concat(sentences)) {
        const key = identity(item, settings)
        if (!upcoming.has(key)) upcoming.set(key, item)
      }
    }
  }
  attempted = new Set([...attempted].filter(key => upcoming.has(key)))
  dispatch()
}

/** 设置读取完成时总是使用最新窗口，退出学习时立即清空。 */
export function preload(positions: Position[]): void {
  windowPositions = positions
  if (!saved && positions.length) {
    void preferences().then(rebuild, () => {})
    return
  }
  rebuild()
}

/** 托盘隐藏保留最新窗口，恢复时继续未尝试的需求。 */
export function setStudyVisible(value: boolean): void {
  studyVisible = value
  if (!value) {
    clearTimeout(idle)
    idle = undefined
  }
  dispatch()
}

/** 前台结束的同一轮事件内，允许下一段连播先进入队列。 */
export function setForeground(value: boolean): void {
  foreground = value
  clearTimeout(idle)
  idle = undefined
  if (!value && studyVisible && upcoming.size && saved && engineOf(saved) === 'local') {
    idle = setTimeout(() => {
      idle = undefined
      dispatch()
    }, 0)
  }
}

/** 撤回播放需求，已经发出的合成可在同一设置下填充缓存。 */
export function cancelDemand(): void {
  current?.resolve()
  current = undefined
  if (!studyVisible || !upcoming.size) clearTimeout(wake)
}

/** 前台通过同一个键提升排队任务或等待已发出的任务。 */
export function generate(item: Utterance, settings: Preferences): Promise<ArrayBuffer | undefined> {
  return new Promise((resolve, reject) => {
    current = { ...item, key: identity(item, settings), checked: false, retried: false, resolve, reject }
    dispatch()
  })
}

/** 为两类请求携带同一版本和读音提示，查缓存不会提交推理。 */
function request(item: Utterance, settings: Preferences, cacheOnly = false): Promise<ArrayBuffer> {
  const { text, kind } = item
  const hint = localHint(item, settings)
  return invoke<ArrayBuffer>('synthesize', {
    text, kind, automatic: false,
    ...(cacheOnly ? { cacheOnly } : {}),
    ...(settings.revision === undefined ? {} : { expectedRevision: settings.revision }),
    ...(hint ? { pronunciationHint: hint } : {}),
  })
}

/** 网络或本地引擎繁忙时直接查询缓存，和合成使用独立名额。 */
async function lookup(demand: Demand, settings: Preferences): Promise<void> {
  const { key } = demand
  lookups.add(key)
  try {
    const bytes = await request(demand, settings, true)
    if (saved?.revision !== settings.revision) return
    if (bytes.byteLength && upcoming.has(key)) attempted.add(key)
    if (current?.key === key) {
      current.checked = true
      if (bytes.byteLength) {
        current.resolve(bytes)
        current = undefined
      }
    }
  } catch (error) {
    if (current?.key === key && saved?.revision === settings.revision) {
      current.reject(error)
      current = undefined
    }
  } finally {
    lookups.delete(key)
    dispatch()
  }
}

/** 先处理前台请求，再按窗口顺序填补一个后台名额。 */
function dispatch(): void {
  const settings = saved
  const engine = settings && engineOf(settings)
  if (!settings || !engine || unavailable(settings)) return
  const delay = engine === 'online' ? resumeAt - Date.now() : 0
  const capacity = engine === 'local' || recovering ? 1 : 2
  let running = [...active.values()].filter(value => value === engine).length
  if (current && !active.has(current.key) && !lookups.has(current.key)) {
    if (delay <= 0 && running < capacity) {
      void run(current.key, current, engine, settings)
      running++
    } else if (!current.checked) {
      void lookup(current, settings)
    }
  }
  if (delay > 0) {
    clearTimeout(wake)
    if (current || (studyVisible && upcoming.size)) {
      wake = setTimeout(dispatch, Math.min(delay, 2_147_483_647))
    }
    return
  }
  // 接管原后台在途任务后，在线可继续准备下一项。
  const backgroundBusy = running > Number(Boolean(current && active.has(current.key)))
  // 缓存查询结束前给前台预留空出的合成名额，避免新预取再次挡住点播。
  if (!studyVisible || running >= capacity || backgroundBusy || (current && !active.has(current.key))) return
  for (const [key, item] of upcoming) {
    if (attempted.has(key) || active.has(key) || lookups.has(key)) continue
    if (engine === 'local' && item.kind === 'sentence' && (foreground || idle !== undefined)) return
    void run(key, item, engine, settings)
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

/** 完成时按最新需求和配置交付结果，在线限流期间暂停后续请求。 */
async function run(key: string, item: Utterance, engine: Engine, settings: Preferences): Promise<void> {
  active.set(key, engine)
  try {
    const bytes = await request(item, settings)
    if (saved?.revision !== settings.revision) return
    if (engine === 'online' && saved && key === identity(item, saved) && Date.now() >= resumeAt) recovering = false
    if (current?.key === key) {
      current.resolve(bytes)
      current = undefined
    }
  } catch (error) {
    if (saved?.revision !== settings.revision) return
    const rate = engine === 'online' && typeof error === 'string' && /^429:(.+):([^:]+)$/.exec(error)
    if (rate && saved && key === identity(item, saved)) {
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
    if (saved?.revision === settings.revision && upcoming.has(key)) attempted.add(key)
    active.delete(key)
    dispatch()
  }
}
