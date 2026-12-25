import { ref } from 'vue'
import { cancelDemand, generate, preferences, updatePreferences, type Preferences, type Utterance } from './generation'

export { preload, setStudyVisible, type Preferences, type Utterance } from './generation'

/** 按钮和设置共用学习页的两类发音。 */
type Kind = Utterance['kind']

/** 避免命中缓存时按钮图标一闪而过。 */
const WAIT_DELAY_MS = 60
/** 只展示当前手动点播的等待状态。 */
export const waitingKind = ref<Kind | null>(null)
/** 正在等待或播放的内容，翻页时只撤销例句。 */
let playing: Kind | undefined
/** 记录播放来源，关闭自动播放时保留手动点播。 */
let autoplay = false
/** 标记播放意图，旧任务完成后不能唤醒已停止的播放器。 */
let playbackId = 0
/** 为等待合成的按钮延迟显示图标。 */
let spinner: ReturnType<typeof setTimeout> | undefined
/** 同一按钮连点时共享等待、限流重试和最终的一次播放。 */
let pendingManual: { text: string, result: Promise<boolean> } | undefined
/** 释放当前播放器，并结束等待它的调用。 */
let finishPlayback: (() => void) | undefined

/** 统一 Tauri 与播放器的错误，保留后端返回的中文原因并兜底未知错误。 */
export function speechError(error: unknown): Error {
  const message = error instanceof Error ? error.message : error
  return new Error(typeof message === 'string' && /[\u3400-\u9fff]/.test(message)
    ? message
    : '语音操作失败，请检查语音设置后重试。')
}

/** 清理当前等待状态，音频一到就恢复喇叭。 */
function clearWaiting(): void {
  clearTimeout(spinner)
  pendingManual = undefined
  waitingKind.value = null
}

/** 停止出声并撤回点播，后台准备仍按学习窗口继续。 */
export function stopSpeech(kind?: Kind): void {
  if (kind && playing !== kind) return
  playbackId++
  playing = undefined
  cancelDemand()
  clearWaiting()
  finishPlayback?.()
}

/** 保存成功后按实际音频参数更新需求，仅撤销受影响的播放。 */
export function speechSettingsChanged(next: Preferences, keyChanged: boolean): void {
  const changed = updatePreferences(next, keyChanged, playing)
  if (!playing) return
  if (changed || (autoplay && !enabled(next, playing))) stopSpeech()
}

/** 自动播放开关只决定是否出声。 */
function enabled(settings: Preferences, kind: Kind): boolean {
  return kind === 'word' ? settings.autoWord : settings.autoSentence
}

/** 播放 MP3 后释放 Blob 地址，停止播放时也完成等待。 */
function playAudio(bytes: ArrayBuffer): Promise<void> {
  const url = URL.createObjectURL(new Blob([bytes], { type: 'audio/mpeg' }))
  return new Promise((resolve, reject) => {
    const audio = new Audio()

    /** 统一清理结束、出错和主动停止的播放器。 */
    const finish = (error?: string) => {
      if (finishPlayback !== stop) return

      finishPlayback = undefined
      audio.onended = null
      audio.onerror = null
      audio.pause()
      audio.removeAttribute('src')
      URL.revokeObjectURL(url)
      if (error) reject(new Error(error))
      else resolve()
    }

    /** 将主动停止视为正常结束。 */
    const stop = () => finish()
    finishPlayback = stop
    audio.onended = stop
    audio.onerror = () => finish('无法播放语音服务返回的 MP3。')
    audio.src = url
    void audio.play().catch(() => finish('无法播放语音，请手动点击播放后重试。'))
  })
}

/** 等待中连点不重置图标和重试次数，已经出声后再点则从头播放。 */
export function speak(text: string, kind: Kind, automatic = false): Promise<boolean> {
  const input = text.trim()
  if (!automatic && playing === kind && pendingManual?.text === input) return pendingManual.result
  const result = playRequest(input, kind, automatic)
  if (!automatic) pendingManual = { text: input, result }
  return result
}

/** 手动点播立即接管播放器，禁用的自动播放不打断已有声音。 */
async function playRequest(text: string, kind: Kind, automatic: boolean): Promise<boolean> {
  if (automatic) {
    const before = playbackId
    const settings = await preferences()
    if (before !== playbackId) return false
    if (!enabled(settings, kind)) return true
  }
  stopSpeech()
  const id = playbackId
  playing = kind
  autoplay = automatic
  if (!automatic) {
    spinner = setTimeout(() => { waitingKind.value = kind }, WAIT_DELAY_MS)
  }
  try {
    if (!automatic) await preferences()
    if (id !== playbackId) return false
    const bytes = await generate({ text, kind })
    if (id !== playbackId || !bytes) return false
    clearWaiting()
    if (!bytes.byteLength) throw new Error('语音服务未返回可播放的音频。')
    await playAudio(bytes)
    return id === playbackId
  } catch (error) {
    if (id !== playbackId) return false
    throw speechError(error)
  } finally {
    if (id === playbackId) {
      clearWaiting()
      playing = undefined
    }
  }
}

/** 表单试听使用尚未保存的参数，独立于学习页的缓存和生成队列。 */
export async function previewSpeech(request: () => Promise<ArrayBuffer>): Promise<void> {
  stopSpeech()
  const id = playbackId
  try {
    const bytes = await request()
    if (id !== playbackId) return
    if (!bytes.byteLength) throw new Error('语音服务未返回可播放的音频。')
    await playAudio(bytes)
  } catch (error) {
    if (id === playbackId) throw speechError(error)
  }
}
