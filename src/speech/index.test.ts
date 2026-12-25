import { invoke } from '@tauri-apps/api/core'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { preload, speak, speechSettingsChanged, stopSpeech } from './index'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }))

/** 用假数据模拟二进制返回，测试期间没有解码或真实发音。 */
const fakeAudio = new ArrayBuffer(10)

/** 记录 WebView 播放行为。 */
const play = vi.fn(async () => {})

/** 记录切换、停止和自然结束时的播放器清理。 */
const pause = vi.fn()

/** 检查每个 Blob URL 是否被及时释放。 */
const revoke = vi.spyOn(URL, 'revokeObjectURL')

/** 提供最小的媒体生命周期，可由测试模拟结束和解码错误。 */
class FakeAudio {
  /** 当前 Blob 地址。 */
  src = ''
  /** 浏览器在播放结束时调用。 */
  onended: (() => void) | null = null
  /** 浏览器在解码失败时调用。 */
  onerror: (() => void) | null = null
  /** 观察发起实际播放的时机。 */
  play = play
  /** 观察停止播放的时机。 */
  pause = pause
  /** 记录最新构造的播放器以触发结束事件。 */
  constructor() { currentAudio = this }

  /** 模拟清理媒体源。 */
  removeAttribute(): void { this.src = '' }
}

/** 最近一次创建的假播放器。 */
let currentAudio: FakeAudio | undefined

/** 手动控制假 IPC 响应，覆盖切换页面和短时间内重复发音。 */
function pendingAudio() {
  let resolve!: (bytes: ArrayBuffer) => void
  const promise = new Promise<ArrayBuffer>((complete) => { resolve = complete })
  return { promise, resolve }
}

describe('学习页发音', () => {
  beforeEach(() => {
    vi.clearAllMocks()
    vi.mocked(invoke).mockReset()
    vi.stubGlobal('Audio', FakeAudio)
    currentAudio = undefined
  })

  afterEach(() => {
    stopSpeech()
    vi.unstubAllGlobals()
  })

  it('自动播放关闭时静默，且已有手动播放可以继续', async () => {
    vi.mocked(invoke).mockResolvedValueOnce(fakeAudio).mockResolvedValueOnce(new ArrayBuffer(0))
    const manual = speak('apple', 'word')
    await vi.waitFor(() => expect(play).toHaveBeenCalledOnce())
    await speak('A green apple.', 'sentence', true)
    expect(invoke).toHaveBeenLastCalledWith('synthesize', { text: 'A green apple.', kind: 'sentence', automatic: true })
    expect(play).toHaveBeenCalledOnce()
    expect(pause).not.toHaveBeenCalled()
    currentAudio?.onended?.()
    await manual
    expect(revoke).toHaveBeenCalledOnce()
  })

  it('手动合成和解码失败都提供中文错误', async () => {
    vi.mocked(invoke).mockRejectedValueOnce('语音服务请求超时。')
    await expect(speak('apple', 'word')).rejects.toThrow('语音服务请求超时。')
    vi.mocked(invoke).mockResolvedValueOnce(fakeAudio)
    const outcome = expect(speak('apple', 'word')).rejects.toThrow('无法播放语音服务返回的 MP3。')
    await vi.waitFor(() => expect(play).toHaveBeenCalledOnce())
    currentAudio?.onerror?.()
    await outcome
    expect(revoke).toHaveBeenCalledOnce()
  })

  it('自动跳过时，正在合成的手动发音仍可播放', async () => {
    const pending = pendingAudio()
    vi.mocked(invoke).mockReturnValueOnce(pending.promise).mockResolvedValueOnce(new ArrayBuffer(0))
    const manual = speak('apple', 'word')
    await speak('A green apple.', 'sentence', true)
    pending.resolve(fakeAudio)
    await vi.waitFor(() => expect(play).toHaveBeenCalledOnce())
    currentAudio?.onended?.()
    await manual
  })

  it('停止后丢弃未返回的音频，播放中停止也释放地址', async () => {
    const pending = pendingAudio()
    vi.mocked(invoke).mockReturnValueOnce(pending.promise).mockResolvedValueOnce(fakeAudio)
    const old = speak('apple', 'word')
    stopSpeech()
    pending.resolve(fakeAudio)
    await old
    expect(play).not.toHaveBeenCalled()
    const next = speak('banana', 'word')
    await vi.waitFor(() => expect(play).toHaveBeenCalledOnce())
    stopSpeech()
    await next
    expect(pause).toHaveBeenCalledOnce()
    expect(revoke).toHaveBeenCalledOnce()
  })

  it('预取最多三个不同单词，并复用正在预取的音频', async () => {
    const pending = pendingAudio()
    vi.mocked(invoke).mockReturnValue(pending.promise)
    preload([' apple ', 'apple', ' ', 'banana', 'cherry', 'grape'])
    preload(['orange'])
    expect(vi.mocked(invoke).mock.calls.map(([, args]) => args)).toEqual([
      { text: 'apple', kind: 'word', automatic: true },
      { text: 'banana', kind: 'word', automatic: true },
      { text: 'cherry', kind: 'word', automatic: true },
    ])
    const result = speak('apple', 'word')
    pending.resolve(fakeAudio)
    await vi.waitFor(() => expect(play).toHaveBeenCalledOnce())
    expect(invoke).toHaveBeenCalledTimes(3)
    currentAudio?.onended?.()
    await result
  })

  it('自动预取被跳过时仍允许手动播放', async () => {
    const pending = pendingAudio()
    vi.mocked(invoke).mockReturnValueOnce(pending.promise).mockResolvedValueOnce(fakeAudio)
    preload(['apple'])
    const manual = speak('apple', 'word')
    pending.resolve(new ArrayBuffer(0))
    await vi.waitFor(() => expect(play).toHaveBeenCalledOnce())
    expect(invoke).toHaveBeenLastCalledWith('synthesize', { text: 'apple', kind: 'word', automatic: false })
    currentAudio?.onended?.()
    await manual
  })

  it('保存新设置后不会播放旧预取的音频', async () => {
    const pending = pendingAudio()
    vi.mocked(invoke).mockReturnValueOnce(pending.promise).mockResolvedValueOnce(fakeAudio)
    preload(['apple'])
    speechSettingsChanged()
    const manual = speak('apple', 'word')
    expect(invoke).toHaveBeenLastCalledWith('synthesize', { text: 'apple', kind: 'word', automatic: false })
    pending.resolve(fakeAudio)
    await vi.waitFor(() => expect(play).toHaveBeenCalledOnce())
    currentAudio?.onended?.()
    await manual
  })
})
