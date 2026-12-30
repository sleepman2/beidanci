import { ref } from 'vue'
import {
  cancelDemand, engineOf, generate, preferences, setForeground, studyVisible, unavailable, updatePreferences,
  type Engine, type Preferences, type Utterance,
} from './generation'

export {
  engineOf, packError, PRELOAD_POSITIONS, preload, setStudyVisible,
  type Engine, type Preferences, type Utterance,
} from './generation'

/** 按钮和设置共用学习页的两类发音。 */
type Kind = Utterance['kind']

/** 避免命中缓存时按钮图标一闪而过。 */
const WAIT_DELAY_MS = 60
/** 本地 WAV 使用固定采样率，播放时保留原始采样时长。 */
const PCM_SAMPLE_RATE = 24_000
/** 快速连播期间复用输出，空闲半分钟后释放音频设备。 */
const AUDIO_IDLE_MS = 30_000
/** 部分 WebView 会挂起恢复请求，短暂等待后交回媒体元素。 */
const AUDIO_RESUME_MS = 40
/** 单个 Web Audio 输出，仅在第一次本地播放时创建。 */
let audioContext: AudioContext | undefined
/** 最后一个音源释放后开始空闲计时。 */
let audioIdle: ReturnType<typeof setTimeout> | undefined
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
let pendingManual: {
  /** 用于识别按钮当前请求的文字。 */
  text: string
  /** 本地同形异音的词头提示。 */
  hint?: string
  /** 共享本次请求及播放的结果。 */
  result: Promise<boolean>
} | undefined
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
  autoplay = false
  cancelDemand()
  clearWaiting()
  finishPlayback?.()
  setForeground(false)
}

/** 保存成功后按实际音频参数更新需求，仅撤销受影响的播放。 */
export function speechSettingsChanged(next: Preferences, keyChanged: boolean): void {
  if (updatePreferences(next, keyChanged, playing, autoplay) && playing) stopSpeech()
}

/** 自动播放开关只决定是否出声。 */
function enabled(settings: Preferences, kind: Kind): boolean {
  return kind === 'word' ? settings.autoWord : settings.autoSentence
}

/** 校验完整 RIFF 边界与 PCM 格式，返回非空数据段的零拷贝视图。 */
function wavPcm(value: DataView): DataView | undefined {
  /** RIFF 及各子块以四个 ASCII 字节标识。 */
  const tag = (start: number) => String.fromCharCode(
    value.getUint8(start), value.getUint8(start + 1), value.getUint8(start + 2), value.getUint8(start + 3),
  )
  if (value.byteLength < 44 || tag(0) !== 'RIFF' || tag(8) !== 'WAVE' ||
      value.getUint32(4, true) + 8 !== value.byteLength) return undefined
  let format = false
  let pcm: DataView | undefined
  for (let start = 12; start < value.byteLength;) {
    if (start + 8 > value.byteLength) return undefined
    const size = value.getUint32(start + 4, true)
    const content = start + 8
    const next = content + size + size % 2
    if (next > value.byteLength) return undefined
    const chunk = tag(start)
    if (chunk === 'fmt ') {
      if (format || size < 16 || value.getUint16(content, true) !== 1 ||
          value.getUint16(content + 2, true) !== 1 || value.getUint32(content + 4, true) !== PCM_SAMPLE_RATE ||
          value.getUint32(content + 8, true) !== PCM_SAMPLE_RATE * 2 || value.getUint16(content + 12, true) !== 2 ||
          value.getUint16(content + 14, true) !== 16) return undefined
      format = true
    } else if (chunk === 'data') {
      if (!format || pcm || size === 0 || size % 2) return undefined
      pcm = new DataView(value.buffer, value.byteOffset + content, size)
    }
    start = next
  }
  return pcm
}

/** 校验音频并交还可直接读取的 PCM 或在线媒体类型。 */
function checkedAudio(bytes: ArrayBuffer, engine: Engine): DataView | 'audio/mpeg' {
  if (!bytes.byteLength) throw new Error('未返回可播放的音频，请检查发音设置。')
  if (engine === 'local') {
    const pcm = wavPcm(new DataView(bytes))
    if (pcm) return pcm
    throw new Error('本地语音返回的 WAV 不完整，请检查或修复本地语音组件。')
  }
  const head = new Uint8Array(bytes)
  if ((head.length >= 10 && head[0] === 0x49 && head[1] === 0x44 && head[2] === 0x33) ||
      (head.length >= 4 && head[0] === 0xff && (head[1] & 0xe6) === 0xe2)) return 'audio/mpeg'
  throw new Error('无法播放语音服务返回的 MP3。')
}

/** 连接测试沿用两种格式的校验，成功后返回对应媒体类型。 */
export function audioType(bytes: ArrayBuffer, engine: Engine): 'audio/wav' | 'audio/mpeg' {
  return checkedAudio(bytes, engine) === 'audio/mpeg' ? 'audio/mpeg' : 'audio/wav'
}

/** 释放硬件输出，后续本地点播可以立即创建新上下文。 */
function closeAudioContext(context: AudioContext): void {
  audioContext = undefined
  if (context.state !== 'closed') void context.close().catch(() => {})
}

/** 把已校验的采样直接写进播放缓冲区，受限时交由调用方回退。 */
function playPcm(pcm: DataView): Promise<boolean> | undefined {
  if (typeof AudioContext !== 'function') return
  let context: AudioContext
  try {
    if (!audioContext || audioContext.state === 'closed') {
      audioContext = new AudioContext({ latencyHint: 'interactive' })
    }
    context = audioContext
  } catch {
    return
  }
  clearTimeout(audioIdle)
  return new Promise(resolve => {
    let source: AudioBufferSourceNode | undefined
    let resumeTimeout: ReturnType<typeof setTimeout> | undefined

    /** 统一释放音源；恢复期被取消或输出失败时关闭上下文。 */
    const finish = (handled: boolean, stopSource = false) => {
      if (finishPlayback !== stop) return
      finishPlayback = undefined
      clearTimeout(resumeTimeout)
      if (source) {
        source.onended = null
        if (stopSource) source.stop()
        source.disconnect()
      }
      if (handled && source) audioIdle = setTimeout(() => closeAudioContext(context), AUDIO_IDLE_MS)
      else closeAudioContext(context)
      resolve(handled)
    }

    /** 主动停止也已处理本次请求，迟到的恢复不会触发回退。 */
    const stop = () => finish(true, true)

    /** 恢复后再次核对播放身份，直接保持 PCM 的原始相对幅度。 */
    const start = () => {
      if (finishPlayback !== stop) return
      clearTimeout(resumeTimeout)
      if (context.state !== 'running') {
        finish(false)
        return
      }
      try {
        const buffer = context.createBuffer(1, pcm.byteLength / 2, PCM_SAMPLE_RATE)
        const samples = buffer.getChannelData(0)
        for (let i = 0; i < samples.length; i++) samples[i] = pcm.getInt16(i * 2, true) / 32768
        source = context.createBufferSource()
        source.buffer = buffer
        source.connect(context.destination)
        source.onended = () => finish(true)
        source.start()
      } catch {
        finish(false)
      }
    }

    finishPlayback = stop
    if (context.state === 'suspended') {
      resumeTimeout = setTimeout(() => finish(false), AUDIO_RESUME_MS)
      void context.resume().then(start, () => finish(false))
    } else {
      start()
    }
  })
}

/** 本地优先直接播放 PCM；切换播放意图后丢弃可能迟到的回退。 */
async function playAudio(bytes: ArrayBuffer, engine: Engine): Promise<void> {
  const payload = checkedAudio(bytes, engine)
  if (payload === 'audio/mpeg') return playMedia(bytes, payload)
  const id = playbackId
  const playback = playPcm(payload)
  if (playback && (await playback || id !== playbackId)) return
  return playMedia(bytes, 'audio/wav')
}

/** 播放 MP3 或回退的完整 WAV，结束、出错或停止时释放媒体源。 */
function playMedia(bytes: ArrayBuffer, type: 'audio/wav' | 'audio/mpeg'): Promise<void> {
  const audio = new Audio()
  const url = URL.createObjectURL(new Blob([bytes], { type }))
  return new Promise((resolve, reject) => {
    /** 忽略旧播放器的回调，避免清除后来创建的播放器。 */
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
    audio.onerror = () => finish(type === 'audio/wav'
      ? '无法播放本地语音返回的 WAV，请检查本地语音组件。'
      : '无法播放语音服务返回的 MP3。')
    audio.src = url
    void audio.play().catch(() => finish('无法播放语音，请手动点击播放后重试。'))
  })
}

/** 等待中连点不重置图标和重试次数，已经出声后再点则从头播放。 */
export function speak(text: string, kind: Kind, automatic = false, pronunciationHint?: string): Promise<boolean> {
  const input = text.trim()
  const hint = pronunciationHint?.trim() || undefined
  if (!automatic && playing === kind && pendingManual?.text === input && pendingManual.hint === hint) {
    return pendingManual.result
  }
  const result = playRequest({ text: input, kind, pronunciationHint: hint }, automatic)
  if (!automatic) pendingManual = { text: input, hint, result }
  return result
}

/** 手动点播立即接管播放器，自动播放不打断已有的手动发音。 */
async function playRequest(item: Utterance, automatic: boolean): Promise<boolean> {
  const { kind } = item
  const before = playbackId
  let settings = automatic ? await preferences() : undefined
  if (settings) {
    if (before !== playbackId || !studyVisible) return false
    if (!enabled(settings, kind)) return true
    if (playing && !autoplay) return false
  }
  stopSpeech()
  const id = playbackId
  playing = kind
  autoplay = automatic
  setForeground(true)
  if (!automatic) {
    spinner = setTimeout(() => { waitingKind.value = kind }, WAIT_DELAY_MS)
  }
  try {
    settings ??= await preferences()
    if (id !== playbackId) return false
    const issue = unavailable(settings)
    const engine = engineOf(settings)
    if (issue || !engine) throw new Error(issue)
    const bytes = await generate(item, settings)
    if (id !== playbackId || !bytes) return false
    clearWaiting()
    await playAudio(bytes, engine)
    return id === playbackId
  } catch (error) {
    if (id !== playbackId) return false
    throw speechError(error)
  } finally {
    if (id === playbackId) {
      clearWaiting()
      playing = undefined
      autoplay = false
      setForeground(false)
    }
  }
}

/** 表单试听使用草稿，停止或离开后不报告试听完成。 */
export async function previewSpeech(request: () => Promise<ArrayBuffer>, engine: Engine): Promise<boolean> {
  stopSpeech()
  const id = playbackId
  try {
    const bytes = await request()
    if (id !== playbackId) return false
    await playAudio(bytes, engine)
    return id === playbackId
  } catch (error) {
    if (id === playbackId) throw speechError(error)
    return false
  }
}
