import { invoke } from '@tauri-apps/api/core'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import {
  audioType, preload, previewSpeech, setStudyVisible, speak, speechSettingsChanged, stopSpeech, waitingKind,
  type Preferences,
} from './index'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }))

/** 用假数据模拟二进制返回，测试期间没有解码或真实发音。 */
const fakeAudio = Uint8Array.from([0xff, 0xfb, 0x90, 0x64]).buffer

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

/** 模拟本地引擎输出的短 PCM WAV，头部和数据长度与真实返回一致。 */
function pcmWav(): ArrayBuffer {
  const bytes = Uint8Array.from([
    82, 73, 70, 70, 38, 0, 0, 0, 87, 65, 86, 69, 102, 109, 116, 32,
    16, 0, 0, 0, 1, 0, 1, 0, 192, 93, 0, 0, 128, 187, 0, 0,
    2, 0, 16, 0, 100, 97, 116, 97, 2, 0, 0, 0, 0, 1,
  ])
  return bytes.buffer
}

/** Web Audio 支持与设备状态由测试控制，避免实际申请音频输出。 */
let initialContextState: AudioContextState
/** 记录共享上下文的创建和关闭。 */
const audioContexts: FakeAudioContext[] = []
/** 模拟恢复成功、被拦截或迟到。 */
const resumeContext = vi.fn<() => Promise<void>>()
/** 模拟 WebView 启动音源时的设备故障。 */
const startSource = vi.fn<() => void>()

/** 记录单次音源的生命周期和实际写入的音量。 */
class FakeBufferSource {
  /** 保存等效于 AudioBuffer 的采样视图。 */
  buffer: { getChannelData: (channel: number) => Float32Array } | null = null
  /** 模拟浏览器自然播完或已入队的回调。 */
  onended: (() => void) | null = null
  /** 记录音源连接。 */
  connect = vi.fn()
  /** 记录音源释放。 */
  disconnect = vi.fn()
  /** 记录开始出声。 */
  start = startSource
  /** 记录主动停播。 */
  stop = vi.fn()
}

/** 模拟可复用的 Web Audio 输出。 */
class FakeAudioContext {
  /** 当前输出状态，可模拟被系统挂起。 */
  state = initialContextState
  /** 同一个输出用于整个会话。 */
  destination = {}
  /** 会话中的音源按创建顺序排列。 */
  sources: FakeBufferSource[] = []
  /** 音源直接写入播放缓冲区的唯一声道。 */
  createBuffer = vi.fn((_channels: number, length: number, _sampleRate: number) => {
    const samples = new Float32Array(length)
    return { getChannelData: () => samples }
  })
  /** 通用解码器从未被调用。 */
  decodeAudioData = vi.fn()
  /** 模拟浏览器同意恢复输出。 */
  resume = vi.fn(async () => {
    await resumeContext()
    if (this.state !== 'closed') this.state = 'running'
  })
  /** 记录释放会话。 */
  close = vi.fn(async () => { this.state = 'closed' })
  /** 观察上下文复用。 */
  constructor() { audioContexts.push(this) }

  /** 每次播放使用新的单次音源。 */
  createBufferSource(): FakeBufferSource {
    const source = new FakeBufferSource()
    this.sources.push(source)
    return source
  }
}

/** 生成含填充块与正负满幅的 WAV，验证定位及幅度换算。 */
function pcmWithPadding(): ArrayBuffer {
  const bytes = new Uint8Array(62)
  bytes.set(new Uint8Array(pcmWav(), 0, 36))
  bytes.set([74, 85, 78, 75, 1, 0, 0, 0, 123, 0, 100, 97, 116, 97, 8, 0, 0, 0], 36)
  const view = new DataView(bytes.buffer)
  view.setUint32(4, bytes.length - 8, true)
  view.setInt16(54, -32768, true)
  view.setInt16(56, -16384, true)
  view.setInt16(58, 0, true)
  view.setInt16(60, 32767, true)
  return bytes.buffer
}

/** 已安装离线组件，同时保留原在线地址和凭据引用。 */
const localSettings: Preferences = {
  ...settings, engine: 'local', localVoice: 'eleanor', localPreload: true, revision: 7, hasKey: true,
  localPack: { status: 'ready', version: 'test-v1', bytes: 32_000_000, voices: ['eleanor'] },
}

/** 以学习页相同的格式提交单词需求。 */
function words(...items: string[]) {
  return items.map(word => ({ word, phonetic: '', sentences: [] }))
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
    vi.stubGlobal('AudioContext', undefined)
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

  it('本地按前两题位去重并先准备单词，只取各题首条有效例句', async () => {
    speechSettingsChanged({ ...localSettings, baseUrl: '' }, false)
    vi.mocked(invoke).mockResolvedValue(pcmWav())
    preload([
      { word: 'read', phonetic: '/riːd/', sentences: [{ en: ' ', zh: '' }, { en: 'Read this.', zh: '' }, { en: 'Second example.', zh: '' }] },
      { word: 'book', phonetic: '', sentences: [] },
      { word: 'ignored', phonetic: '', sentences: [{ en: 'Ignored too.', zh: '' }] },
    ])
    await vi.waitFor(() => expect(requests()).toEqual(['read', 'book', 'Read this.']))
    expect(invoke).toHaveBeenNthCalledWith(1, 'synthesize', {
      text: 'read', kind: 'word', automatic: false, expectedRevision: 7, pronunciationHint: '/riːd/',
    })
    expect(play).not.toHaveBeenCalled()

    preload([undefined, ...words('second', 'third')])
    await vi.waitFor(() => expect(requests()).toEqual(['read', 'book', 'Read this.', 'second']))
  })

  it('本地缓存查询绕过在途推理，过期点播退出，未命中时最新点播优先', async () => {
    speechSettingsChanged(localSettings, false)
    const background = pendingAudio()
    const cacheMiss = pendingAudio()
    const wav = pcmWav()
    vi.mocked(invoke).mockReturnValueOnce(background.promise).mockResolvedValueOnce(wav)
      .mockReturnValueOnce(cacheMiss.promise).mockResolvedValue(wav)
    preload(words('background', 'next'))

    const hit = speak('read', 'word', false, '/rɛd/')
    await vi.waitFor(() => expect(play).toHaveBeenCalledOnce())
    expect(requests()).toEqual(['background'])
    expect(invoke).toHaveBeenLastCalledWith('synthesize', {
      text: 'read', kind: 'word', automatic: false, expectedRevision: 7, cacheOnly: true, pronunciationHint: '/rɛd/',
    })
    const miss = speak('book', 'word')
    await vi.waitFor(() => expect(invoke).toHaveBeenCalledTimes(3))
    expect(await hit).toBe(false)
    expect(requests()).toEqual(['background'])
    background.resolve(wav)
    await background.promise
    expect(requests()).toEqual(['background'])
    cacheMiss.resolve(new ArrayBuffer(0))
    await vi.waitFor(() => expect(play).toHaveBeenCalledTimes(2))
    expect(requests()).toEqual(['background', 'book', 'next'])
    currentAudio?.onended?.()
    expect(await miss).toBe(true)
  })

  it('在线预取只处理前五题，滑动窗口只补新题的词和首句', async () => {
    const positions = words('a', 'b', 'c', 'd', 'e', 'f').map(entry => ({
      ...entry, sentences: [{ en: entry.word + ' first.', zh: '' }, { en: 'ignored', zh: '' }],
    }))
    preload(positions)
    await vi.waitFor(() => expect(requests()).toEqual([
      'a', 'a first.', 'b', 'b first.', 'c', 'c first.', 'd', 'd first.', 'e', 'e first.',
    ]))
    preload(positions.slice(1))
    await vi.waitFor(() => expect(requests().slice(10)).toEqual(['f', 'f first.']))
    expect(play).not.toHaveBeenCalled()
  })

  it('停用本地预取不影响点播，缺包及未知模式不派发请求', async () => {
    speechSettingsChanged({ ...localSettings, localPreload: false }, false)
    vi.mocked(invoke).mockResolvedValue(pcmWav())
    preload(words('apple'))
    expect(invoke).not.toHaveBeenCalled()
    const manual = speak('pear', 'word')
    await vi.waitFor(() => expect(play).toHaveBeenCalledOnce())
    currentAudio?.onended?.()
    expect(await manual).toBe(true)
    expect(requests()).toEqual(['pear'])

    speechSettingsChanged({ ...localSettings, localPack: { status: 'missing', voices: [], version: null, bytes: null } }, false)
    await expect(speak('pear', 'word')).rejects.toThrow('请重新安装当前平台的拾词发布包')
    speechSettingsChanged({ ...localSettings, engine: 'unknown' }, false)
    await expect(speak('pear', 'word')).rejects.toThrow('发音模式无法识别')
    expect(requests()).toEqual(['pear'])
  })

  it('离线切回在线后仅新需求派发，旧回调不会停止新播放器', async () => {
    speechSettingsChanged(localSettings, false)
    const last = pendingAudio()
    vi.mocked(invoke).mockResolvedValueOnce(pcmWav()).mockReturnValueOnce(last.promise)
    const first = speak('local', 'word')
    await vi.waitFor(() => expect(play).toHaveBeenCalledOnce())
    const ended = currentAudio?.onended
    const second = speak('later', 'word')
    await vi.waitFor(() => expect(requests()).toEqual(['local', 'later']))
    preload(words('later', 'discard'))
    speechSettingsChanged({ ...settings, engine: 'online', revision: 8 }, false)

    const online = speak('online', 'word', false, '/ignored/')
    await vi.waitFor(() => expect(play).toHaveBeenCalledTimes(2))
    ended?.()
    last.resolve(pcmWav())
    expect(await first).toBe(false)
    expect(await second).toBe(false)
    expect(requests()).toEqual(['local', 'later', 'online'])
    expect(invoke).toHaveBeenLastCalledWith('synthesize', {
      text: 'online', kind: 'word', automatic: false, expectedRevision: 8,
    })
    currentAudio?.onended?.()
    expect(await online).toBe(true)
    expect(revoke).toHaveBeenCalledTimes(2)
  })

  it('校验 WAV 和 MP3，停止试听后丢弃迟到音频', async () => {
    const wav = pcmWav()
    expect(audioType(wav, 'local')).toBe('audio/wav')
    expect(audioType(fakeAudio, 'online')).toBe('audio/mpeg')
    expect(() => audioType(wav.slice(0, -2), 'local')).toThrow('WAV 不完整')
    expect(() => audioType(new ArrayBuffer(0), 'local')).toThrow('未返回可播放的音频')
    expect(() => audioType(fakeAudio, 'local')).toThrow('WAV 不完整')
    expect(() => audioType(wav, 'online')).toThrow('MP3')
    const malformed = wav.slice(0)
    new DataView(malformed).setUint32(40, 200, true)
    expect(() => audioType(malformed, 'local')).toThrow('WAV 不完整')

    const pending = pendingAudio()
    const preview = previewSpeech(() => pending.promise, 'local')
    stopSpeech()
    pending.resolve(wav)
    expect(await preview).toBe(false)
    expect(play).not.toHaveBeenCalled()
  })

  it('播放器拒绝播放时回收地址，随后仍可完整播放', async () => {
    play.mockRejectedValueOnce(new Error('blocked'))
    await expect(speak('apple', 'word')).rejects.toThrow('请手动点击播放')
    expect(revoke).toHaveBeenCalledOnce()
    const replay = speak('apple', 'word')
    await vi.waitFor(() => expect(play).toHaveBeenCalledTimes(2))
    currentAudio?.onended?.()
    expect(await replay).toBe(true)
    expect(revoke).toHaveBeenCalledTimes(2)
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

  it('在线冷却期间保存离线模式，立即本地播放并撤销旧服务重试', async () => {
    vi.useFakeTimers()
    vi.mocked(invoke).mockRejectedValueOnce('429:5:请求过多。').mockResolvedValueOnce(pcmWav())
    const previous = speak('apple', 'word')
    await vi.advanceTimersByTimeAsync(100)
    speechSettingsChanged(localSettings, false)
    expect(await previous).toBe(false)
    const local = speak('pear', 'word')
    await vi.advanceTimersByTimeAsync(0)
    expect(play).toHaveBeenCalledOnce()
    currentAudio?.onended?.()
    expect(await local).toBe(true)
    await vi.advanceTimersByTimeAsync(5000)
    expect(requests()).toEqual(['apple', 'pear'])
  })

  describe('本地 Web Audio 播放', () => {
    beforeEach(() => {
      vi.useFakeTimers()
      vi.stubGlobal('AudioContext', FakeAudioContext)
      initialContextState = 'running'
      audioContexts.length = 0
      resumeContext.mockReset().mockResolvedValue(undefined)
      startSource.mockReset()
    })

    afterEach(async () => {
      stopSpeech()
      await vi.advanceTimersByTimeAsync(30_000)
    })

    it('等待点播去重，字节到达立即播放原幅 PCM，试听复用上下文', async () => {
      speechSettingsChanged(localSettings, false)
      const pending = pendingAudio()
      vi.mocked(invoke).mockReturnValueOnce(pending.promise)
      const result = speak('read', 'word')
      await vi.advanceTimersByTimeAsync(60)
      expect(waitingKind.value).toBe('word')
      expect(speak('read', 'word')).toBe(result)
      expect(audioContexts).toHaveLength(0)

      pending.resolve(pcmWithPadding())
      await vi.advanceTimersByTimeAsync(0)
      const [context] = audioContexts
      expect(waitingKind.value).toBeNull()
      expect(requests()).toEqual(['read'])
      expect(context.createBuffer).toHaveBeenCalledExactlyOnceWith(1, 4, 24_000)
      const [source] = context.sources
      expect(Array.from(source.buffer!.getChannelData(0))).toEqual([-1, -0.5, 0, 32767 / 32768])
      expect(source.connect).toHaveBeenCalledExactlyOnceWith(context.destination)
      expect(startSource).toHaveBeenCalledOnce()
      expect(context.decodeAudioData).not.toHaveBeenCalled()
      expect(play).not.toHaveBeenCalled()
      source.onended?.()
      expect(await result).toBe(true)
      expect(source.onended).toBeNull()
      expect(source.disconnect).toHaveBeenCalledOnce()

      const preview = previewSpeech(async () => pcmWav(), 'local')
      await vi.advanceTimersByTimeAsync(0)
      expect(audioContexts).toHaveLength(1)
      expect(startSource).toHaveBeenCalledTimes(2)
      context.sources[1].onended?.()
      expect(await preview).toBe(true)
    })

    it('停掉旧音源，迟到结束无法干扰新音源和后续 MP3', async () => {
      const old = previewSpeech(async () => pcmWav(), 'local')
      await vi.advanceTimersByTimeAsync(0)
      const [context] = audioContexts
      const [source] = context.sources
      const ended = source.onended
      const next = previewSpeech(async () => pcmWav(), 'local')
      await vi.advanceTimersByTimeAsync(0)
      expect(await old).toBe(false)
      expect(source.stop).toHaveBeenCalledOnce()
      expect(source.disconnect).toHaveBeenCalledOnce()
      const latest = context.sources[1]
      ended?.()
      expect(latest.stop).not.toHaveBeenCalled()
      expect(latest.disconnect).not.toHaveBeenCalled()

      const online = previewSpeech(async () => fakeAudio, 'online')
      await vi.advanceTimersByTimeAsync(0)
      expect(await next).toBe(false)
      expect(latest.stop).toHaveBeenCalledOnce()
      expect(play).toHaveBeenCalledOnce()
      expect(context.sources).toHaveLength(2)
      ended?.()
      expect(pause).not.toHaveBeenCalled()
      currentAudio?.onended?.()
      expect(await online).toBe(true)
      expect(revoke).toHaveBeenCalledOnce()
    })

    it('每次播放延后空闲关闭，长音频播放期间不关闭，释放后可重新创建', async () => {
      const first = previewSpeech(async () => pcmWav(), 'local')
      await vi.advanceTimersByTimeAsync(0)
      const [context] = audioContexts
      context.sources[0].onended?.()
      expect(await first).toBe(true)
      await vi.advanceTimersByTimeAsync(29_999)

      const next = previewSpeech(async () => pcmWav(), 'local')
      await vi.advanceTimersByTimeAsync(30_000)
      expect(audioContexts).toHaveLength(1)
      expect(context.close).not.toHaveBeenCalled()
      context.sources[1].onended?.()
      expect(await next).toBe(true)
      await vi.advanceTimersByTimeAsync(29_999)
      expect(context.close).not.toHaveBeenCalled()
      await vi.advanceTimersByTimeAsync(1)
      expect(context.close).toHaveBeenCalledOnce()

      const replay = previewSpeech(async () => pcmWav(), 'local')
      await vi.advanceTimersByTimeAsync(0)
      expect(audioContexts).toHaveLength(2)
      audioContexts[1].sources[0].onended?.()
      expect(await replay).toBe(true)
    })

    it('输出恢复成功后从 PCM 播放，停止时无需等待迟到的恢复', async () => {
      initialContextState = 'suspended'
      const first = previewSpeech(async () => pcmWav(), 'local')
      await vi.advanceTimersByTimeAsync(0)
      const [context] = audioContexts
      expect(context.resume).toHaveBeenCalledOnce()
      expect(startSource).toHaveBeenCalledOnce()
      expect(play).not.toHaveBeenCalled()
      context.sources[0].onended?.()
      expect(await first).toBe(true)

      context.state = 'suspended'
      const resume = pendingAudio()
      resumeContext.mockReturnValueOnce(resume.promise.then(() => {}))
      const stopped = previewSpeech(async () => pcmWav(), 'local')
      await vi.advanceTimersByTimeAsync(0)
      stopSpeech()
      expect(await stopped).toBe(false)
      const online = previewSpeech(async () => fakeAudio, 'online')
      await vi.advanceTimersByTimeAsync(0)
      resume.resolve(new ArrayBuffer(0))
      await vi.advanceTimersByTimeAsync(50)
      expect(startSource).toHaveBeenCalledOnce()
      expect(play).toHaveBeenCalledOnce()
      currentAudio?.onended?.()
      expect(await online).toBe(true)
    })

    it('恢复悬挂时及时退回媒体元素，迟到恢复不会重复发音', async () => {
      initialContextState = 'suspended'
      const resume = pendingAudio()
      resumeContext.mockReturnValueOnce(resume.promise.then(() => {}))
      const result = previewSpeech(async () => pcmWav(), 'local')
      await vi.advanceTimersByTimeAsync(0)
      const [context] = audioContexts
      expect(context.resume).toHaveBeenCalledOnce()
      expect(play).not.toHaveBeenCalled()
      await vi.advanceTimersByTimeAsync(50)
      expect(play).toHaveBeenCalledOnce()
      expect(context.close).toHaveBeenCalledOnce()
      resume.resolve(new ArrayBuffer(0))
      await vi.advanceTimersByTimeAsync(0)
      expect(startSource).not.toHaveBeenCalled()
      currentAudio?.onended?.()
      expect(await result).toBe(true)
      expect(revoke).toHaveBeenCalledOnce()
    })

    it('拒绝恢复和音源启动失败时回退，损坏 WAV 不交给任一播放器', async () => {
      initialContextState = 'suspended'
      resumeContext.mockRejectedValueOnce(new Error('blocked'))
      const rejected = previewSpeech(async () => pcmWav(), 'local')
      await vi.advanceTimersByTimeAsync(0)
      expect(play).toHaveBeenCalledOnce()
      expect(audioContexts[0].close).toHaveBeenCalledOnce()
      currentAudio?.onended?.()
      expect(await rejected).toBe(true)

      initialContextState = 'running'
      startSource.mockImplementationOnce(() => { throw new Error('device unavailable') })
      const failed = previewSpeech(async () => pcmWav(), 'local')
      await vi.advanceTimersByTimeAsync(0)
      expect(play).toHaveBeenCalledTimes(2)
      expect(audioContexts[1].sources[0].disconnect).toHaveBeenCalledOnce()
      expect(audioContexts[1].close).toHaveBeenCalledOnce()
      currentAudio?.onended?.()
      expect(await failed).toBe(true)

      await expect(previewSpeech(async () => pcmWav().slice(0, -1), 'local')).rejects.toThrow('WAV 不完整')
      expect(audioContexts).toHaveLength(2)
      expect(play).toHaveBeenCalledTimes(2)
    })
  })

})
