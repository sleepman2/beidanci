import { invoke } from '@tauri-apps/api/core'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import {
  preload, setStudyVisible, speak, speechSettingsChanged, stopSpeech, waitingKind, type Preferences,
} from './index'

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

/** 测试服务默认关闭两种自动播放。 */
const settings: Preferences = {
  baseUrl: 'http://localhost/v1/audio/speech', voice: 'Ava', wordSpeed: 0.9, sentenceSpeed: 1,
  autoWord: false, autoSentence: false, hasKey: false,
}

/** 以学习页相同的格式提交单词需求。 */
function words(...items: string[]) {
  return items.map(text => ({ text, kind: 'word' as const }))
}

/** 仅统计可能发起网络请求的调用。 */
function requests() {
  return vi.mocked(invoke).mock.calls.flatMap(([command, args]) => {
    const input = args as { text: string, cacheOnly?: boolean }
    return command === 'synthesize' && !input.cacheOnly ? [input.text] : []
  })
}

describe('学习页发音', () => {
  beforeEach(() => {
    vi.clearAllMocks()
    vi.mocked(invoke).mockReset().mockResolvedValue(fakeAudio)
    vi.stubGlobal('Audio', FakeAudio)
    currentAudio = undefined
    speechSettingsChanged(settings, true)
    setStudyVisible(true)
  })

  afterEach(() => {
    preload([])
    stopSpeech()
    vi.useRealTimers()
    vi.unstubAllGlobals()
  })

  it('关闭自动播放仍准备语音，自动跳过保留手动发音', async () => {
    const manual = speak('apple', 'word')
    await vi.waitFor(() => expect(play).toHaveBeenCalledOnce())
    preload(words('pear'))
    await speak('A green apple.', 'sentence', true)
    expect(requests()).toEqual(['apple', 'pear'])
    expect(pause).not.toHaveBeenCalled()
    currentAudio?.onended?.()
    expect(await manual).toBe(true)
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

  it('纯后台串行补位，滑动窗口移除过期项，隐藏时暂停，恢复后继续', async () => {
    const pending = pendingAudio()
    vi.mocked(invoke).mockReturnValueOnce(pending.promise)
    preload(words(' apple ', 'apple', ' ', 'banana', 'grape'))
    expect(requests()).toEqual(['apple'])
    preload(words('apple', 'banana', 'orange'))
    setStudyVisible(false)
    pending.resolve(fakeAudio)
    await pending.promise
    expect(requests()).toEqual(['apple'])
    setStudyVisible(true)
    await vi.waitFor(() => expect(requests()).toEqual(['apple', 'banana', 'orange']))
    preload(words('banana', 'orange', 'plum'))
    expect(requests()).toEqual(['apple', 'banana', 'orange', 'plum'])
    expect(play).not.toHaveBeenCalled()
  })

  it('排队项连点十次仅提升一次，原后台继续，字节到达后立即恢复喇叭', async () => {
    vi.useFakeTimers()
    const background = pendingAudio()
    const clicked = pendingAudio()
    vi.mocked(invoke).mockReturnValueOnce(background.promise).mockReturnValueOnce(clicked.promise)
    preload(words('apple', 'pear', 'banana'))
    const plays = Array.from({ length: 10 }, () => speak('banana', 'word'))
    await vi.advanceTimersByTimeAsync(59)
    expect(waitingKind.value).toBeNull()
    expect(requests()).toEqual(['apple', 'banana'])
    await vi.advanceTimersByTimeAsync(1)
    expect(waitingKind.value).toBe('word')
    clicked.resolve(fakeAudio)
    await vi.advanceTimersByTimeAsync(0)
    expect(waitingKind.value).toBeNull()
    expect(play).toHaveBeenCalledOnce()
    expect(requests()).toEqual(['apple', 'banana'])
    background.resolve(fakeAudio)
    await vi.advanceTimersByTimeAsync(0)
    expect(requests()).toEqual(['apple', 'banana', 'pear'])
    currentAudio?.onended?.()
    expect(new Set(plays).size).toBe(1)
    expect(await plays[0]).toBe(true)
  })

  it('点击接管在途后台，停止后可再接管，同样语速跨类型共用合成', async () => {
    const pending = pendingAudio()
    vi.mocked(invoke).mockReturnValueOnce(pending.promise)
    speechSettingsChanged({ ...settings, wordSpeed: 1 }, false)
    preload(words('apple'))
    const first = speak('apple', 'word')
    await Promise.resolve()
    stopSpeech()
    expect(await first).toBe(false)
    const second = speak(' apple ', 'sentence')
    await Promise.resolve()
    pending.resolve(fakeAudio)
    await vi.waitFor(() => expect(play).toHaveBeenCalledOnce())
    expect(requests()).toEqual(['apple'])
    stopSpeech()
    expect(await second).toBe(false)
    expect(pause).toHaveBeenCalledOnce()
    expect(revoke).toHaveBeenCalledOnce()
  })

  it('两路占满时热缓存仍能播放，过期排队点播不发请求', async () => {
    const pending = pendingAudio()
    vi.mocked(invoke).mockReturnValueOnce(pending.promise).mockReturnValueOnce(pending.promise)
      .mockResolvedValueOnce(new ArrayBuffer(0))
    preload(words('background', 'cached'))
    const old = speak('old', 'word')
    await Promise.resolve()
    const queued = speak('queued', 'word')
    await vi.waitFor(() => expect(invoke).toHaveBeenCalledTimes(3))
    const cached = speak('cached', 'word')
    await vi.waitFor(() => expect(play).toHaveBeenCalledOnce())
    expect(invoke).toHaveBeenLastCalledWith('synthesize', {
      text: 'cached', kind: 'word', automatic: false, cacheOnly: true,
    })
    pending.resolve(fakeAudio)
    currentAudio?.onended?.()
    expect(await Promise.all([old, queued, cached])).toEqual([false, false, true])
    expect(requests()).toEqual(['background', 'old'])
    expect(invoke).toHaveBeenCalledTimes(4)
  })

  it('只改自动播放及无关语速保留手动点播，换密钥后丢弃旧结果', async () => {
    const pending = pendingAudio()
    vi.mocked(invoke).mockReturnValueOnce(pending.promise)
    const first = speak('apple', 'word')
    await Promise.resolve()
    speechSettingsChanged({ ...settings, autoWord: true, sentenceSpeed: 1.2 }, false)
    pending.resolve(fakeAudio)
    await vi.waitFor(() => expect(play).toHaveBeenCalledOnce())
    speechSettingsChanged(settings, true)
    expect(await first).toBe(false)
    const later = pendingAudio()
    vi.mocked(invoke).mockReturnValueOnce(later.promise)
    const obsolete = speak('apple', 'word')
    await Promise.resolve()
    speechSettingsChanged({ ...settings, wordSpeed: 1.2 }, false)
    later.resolve(fakeAudio)
    expect(await obsolete).toBe(false)
    expect(play).toHaveBeenCalledOnce()
  })

  it('限流按服务要求等待，只重试一次，失败后能继续补位', async () => {
    vi.useFakeTimers()
    vi.mocked(invoke).mockRejectedValueOnce('429:2:请求过多。').mockRejectedValueOnce('429:1:请求过多。')
    const outcome = expect(speak('apple', 'word')).rejects.toThrow('请求过多。')
    await vi.advanceTimersByTimeAsync(0)
    preload(words('pear'))
    await vi.advanceTimersByTimeAsync(1999)
    expect(requests()).toEqual(['apple'])
    await vi.advanceTimersByTimeAsync(1)
    await outcome
    expect(requests()).toEqual(['apple', 'apple'])
    expect(waitingKind.value).toBeNull()
    await vi.advanceTimersByTimeAsync(1000)
    expect(requests()).toEqual(['apple', 'apple', 'pear'])
  })

  it('限流时停止会撤销重试，切换例句不会让旧合成出声', async () => {
    vi.useFakeTimers()
    vi.mocked(invoke).mockRejectedValueOnce('429:1:请求过多。')
    const old = speak('first', 'sentence')
    await vi.advanceTimersByTimeAsync(100)
    expect(waitingKind.value).toBe('sentence')
    stopSpeech('sentence')
    expect(waitingKind.value).toBeNull()
    await vi.advanceTimersByTimeAsync(1100)
    expect(await old).toBe(false)
    expect(requests()).toEqual(['first'])
    expect(play).not.toHaveBeenCalled()
  })

  it('按 HTTP 日期冷却，等待期间连点不重置图标和重试次数', async () => {
    vi.useFakeTimers()
    vi.setSystemTime(new Date('2026-12-25T10:00:00Z'))
    vi.mocked(invoke).mockRejectedValueOnce('429:Fri, 25 Dec 2026 10:00:02 GMT:请求过多。')
      .mockRejectedValueOnce('429:1:请求过多。')
    const first = speak('apple', 'word')
    const outcome = expect(first).rejects.toThrow('请求过多。')
    await vi.advanceTimersByTimeAsync(1500)
    expect(speak('apple', 'word')).toBe(first)
    expect(waitingKind.value).toBe('word')
    expect(requests()).toEqual(['apple'])
    await vi.advanceTimersByTimeAsync(500)
    await outcome
    expect(requests()).toEqual(['apple', 'apple'])
  })
})
