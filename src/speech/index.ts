import { invoke } from '@tauri-apps/api/core'

/** 区分学习页的单词和例句发音。 */
type Kind = 'word' | 'sentence'

/** 预取的单词数量上限，同时限制旧页面尚未结束的请求。 */
const PRELOAD_LIMIT = 3

/** 记住预取时的设置版本，避免保存后复用旧音频。 */
interface Preload {
  /** 请求开始时的设置版本。 */
  revision: number
  /** 请求完成后由播放复用的 MP3。 */
  result: Promise<ArrayBuffer>
}

/** 正在运行的预取按文本去重。 */
const preloads = new Map<string, Preload>()

/** 每次保存后递增，淘汰旧配置的预取结果。 */
let revision = 0

/** 为每次播放和停止操作分配递增编号。 */
let operationId = 0

/** 最近一次开始播放、请求手动播放或停止的编号。 */
let playbackId = 0

/** 释放当前播放器，并结束等待它的调用。 */
let finishPlayback: (() => void) | undefined

/** 统一 Tauri 与播放器的错误，保留后端返回的中文原因并兜底未知错误。 */
export function speechError(error: unknown): Error {
  const message = error instanceof Error ? error.message : error
  return new Error(typeof message === 'string' && /[\u3400-\u9fff]/.test(message)
    ? message
    : '语音操作失败，请检查语音设置后重试。')
}

/** 中止当前播放，忽略仍在合成的旧结果。 */
export function stopSpeech(): void {
  playbackId = ++operationId
  finishPlayback?.()
}

/** 保存成功后废弃在上一版偏好下开始的预取和播放。 */
export function speechSettingsChanged(): void {
  revision += 1
  stopSpeech()
}

/** 取回 Windows 端返回的二进制 MP3，空响应代表静默跳过自动发音。 */
async function synthesize(text: string, kind: Kind, automatic: boolean): Promise<ArrayBuffer> {
  return invoke<ArrayBuffer>('synthesize', { text, kind, automatic })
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

/** 播放尚未被替换的合成结果，静默跳过的自动请求保留当前发音。 */
async function playLatest(request: () => Promise<ArrayBuffer>, automatic = false): Promise<void> {
  const id = ++operationId
  if (!automatic) {
    playbackId = id
    finishPlayback?.()
  }
  try {
    const bytes = await request()
    if (id < playbackId) return
    if (bytes.byteLength === 0) {
      if (automatic) return
      throw new Error('语音服务未返回可播放的音频。')
    }
    playbackId = id
    finishPlayback?.()
    await playAudio(bytes)
  } catch (error) {
    if (id < playbackId) return
    throw speechError(error)
  }
}

/** 发音并等待播放结束或被新操作替换，手动失败时向调用者抛出中文错误。 */
export async function speak(text: string, kind: Kind, automatic = false): Promise<void> {
  const input = text.trim()
  await playLatest(async () => {
    const preload = kind === 'word' ? preloads.get(input) : undefined
    if (preload?.revision === revision) {
      const bytes = await preload.result.catch(() => undefined)
      if (bytes && (automatic || bytes.byteLength > 0)) return bytes
    }
    return synthesize(input, kind, automatic)
  }, automatic)
}

/** 播放设置页当前表单的试听音频。 */
export function previewSpeech(request: () => Promise<ArrayBuffer>): Promise<void> {
  return playLatest(request)
}

/** 预取最多三个不同的单词，只填充缓存且不播放。 */
export function preload(words: string[]): void {
  for (const word of words) {
    if (preloads.size >= PRELOAD_LIMIT) break
    const text = word.trim()
    if (!text || preloads.has(text)) continue

    const result = synthesize(text, 'word', true)
    preloads.set(text, { revision, result })
    /** 预取是尽力而为，结束后释放名额，实际播放请求仍报告错误。 */
    const done = () => preloads.delete(text)
    void result.then(done, done)
  }
}
