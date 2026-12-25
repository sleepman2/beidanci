import { invoke } from '@tauri-apps/api/core'
import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { cssVariables, palette, parseTheme, schemeOf, useAppearance } from './index'
import type { Appearance, Theme } from './index'
import type { Scheme } from './presets'
import { presets } from './presets'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }))
vi.mock('@tauri-apps/api/window', () => ({ getCurrentWindow: () => nativeWindow }))

/** 以可控原生窗口模拟系统主题查询和变化通知。 */
const nativeWindow = {
  theme: vi.fn<() => Promise<Scheme | null>>(),
  onThemeChanged: vi.fn<(notify: (event: { payload: Scheme }) => void) => Promise<() => void>>(),
}
/** 内置主题在选择器中使用和自定义主题相同的结构。 */
const ocean: Theme = { id: 'ocean', name: '深海', base: 'ocean', colors: {} }
/** 一套带覆盖值的日间主题，可用于验证切换分组和删除回退。 */
const custom: Theme = {
  id: '76094e88-75d6-411f-9543-bbe3ffc0680a',
  name: '自己的主题',
  base: 'paper',
  colors: { accent: '#123ABC' },
}

describe('主题文件', () => {
  it('修剪 Unicode 名称并丢弃导入标识，只返回覆盖值', () => {
    const name = '🍵'.repeat(32)
    expect(parseTheme({ ...custom, name: ' \u0085' + name + '　' })).toEqual({
      name, base: 'paper', colors: { accent: '#123ABC' },
    })
    expect(() => parseTheme({ ...custom, name: name + '茶' })).toThrow('主题名称')
    expect(() => parseTheme({ ...custom, name: '　' })).toThrow('主题名称')
    expect(parseTheme({ name: '空覆盖', base: 'paper', colors: {} }).colors).toEqual({})
  })

  it('拒绝未知字段、未知基础、非对象颜色和未知颜色键', () => {
    expect(() => parseTheme({ ...custom, colour: {} })).toThrow('colour')
    expect(() => parseTheme({ ...custom, base: custom.id })).toThrow('基础主题')
    expect(() => parseTheme({ ...custom, colors: [] })).toThrow('颜色')
    expect(() => parseTheme({ ...custom, colors: { surprise: '#123456' } })).toThrow('surprise')
    expect(() => parseTheme(JSON.parse('{"name":"测试","base":"paper","colors":{"__proto__":"#123456"}}')))
      .toThrow('__proto__')
  })

  it.each(['#abc', '#12345678', '#123456\n', '#zzzzzz', 123456, null])(
    '拒绝无效颜色 %s 并指出字段',
    (accent) => expect(() => parseTheme({ ...custom, colors: { accent } })).toThrow('accent'),
  )

  it('用基础色补全，转换全部 CSS 变量并在基础缺失时回退', () => {
    const colors = palette(custom)
    expect(colors).toMatchObject({ canvas: '#f6f0e5', accent: '#123ABC', heroText: '#64442b' })
    expect(schemeOf(ocean)).toBe('dark')
    expect(schemeOf(custom)).toBe('light')
    expect(cssVariables(colors)).toMatchObject({
      '--accent': '#123ABC', '--accent-hover': '#7d3c1b', '--hero-text': '#64442b',
    })
    expect(Object.keys(cssVariables(colors))).toHaveLength(Object.keys(presets[0].colors).length)
    const missing = { ...custom, base: '已丢失' }
    expect(schemeOf(missing)).toBe('light')
    expect(palette(missing)).toEqual(presets[0].colors)
  })
})

describe('应用外观', () => {
  beforeEach(() => {
    setActivePinia(createPinia())
    vi.resetAllMocks()
  })

  afterEach(() => vi.unstubAllGlobals())

  it('读取失败时保留启动前的完整默认配色并显示错误', async () => {
    vi.mocked(invoke).mockRejectedValueOnce('数据库不可用')
    const appearance = useAppearance()
    expect(appearance.colors).toEqual(presets[0].colors)
    await appearance.init()
    expect(invoke).toHaveBeenCalledExactlyOnceWith('get_appearance')
    expect(appearance.prefs).toEqual({ mode: 'light', light: 'shici-light', dark: 'shici-dark', custom: [] })
    expect(appearance.colors).toEqual(presets[0].colors)
    expect(appearance.error).toContain('读取外观设置失败')
  })

  it('根据原生主题恢复跟随系统，选择另一组后保持跟随，并在卸载后清理监听', async () => {
    const restored: Appearance = { mode: 'system', light: 'paper', dark: 'shici-dark', custom: [] }
    const media = Object.assign(new EventTarget(), { matches: false })
    vi.stubGlobal('window', { matchMedia: () => media })
    vi.mocked(invoke).mockResolvedValueOnce(restored)
    nativeWindow.theme.mockResolvedValueOnce('light')
    const stopNative = vi.fn()
    nativeWindow.onThemeChanged.mockResolvedValueOnce(stopNative)
    const appearance = useAppearance()
    const stop = appearance.watchSystemTheme()
    await appearance.init()
    expect(appearance.scheme).toBe('light')
    expect(appearance.colors.canvas).toBe('#f6f0e5')

    expect(await appearance.select(ocean)).toBe(true)
    expect(invoke).toHaveBeenLastCalledWith('save_appearance', { draft: { ...restored, dark: 'ocean' } })
    expect(appearance.scheme).toBe('light')

    nativeWindow.onThemeChanged.mock.calls[0][0]({ payload: 'dark' })
    expect(appearance.scheme).toBe('dark')
    expect(appearance.colors.canvas).toBe('#0b1526')
    stop()
    await vi.waitFor(() => expect(stopNative).toHaveBeenCalledOnce())
  })

  it('原生主题不可用时跟随 WebView，并在恢复手动模式后忽略系统变化', async () => {
    const media = Object.assign(new EventTarget(), { matches: true })
    vi.stubGlobal('window', { matchMedia: () => media })
    nativeWindow.theme.mockRejectedValueOnce('不可用')
    nativeWindow.onThemeChanged.mockRejectedValueOnce('不可用')
    const appearance = useAppearance()
    const stop = appearance.watchSystemTheme()

    expect(await appearance.setMode('system')).toBe(true)
    expect(appearance.scheme).toBe('dark')
    media.matches = false
    media.dispatchEvent(new Event('change'))
    expect(appearance.scheme).toBe('light')
    expect(await appearance.select(ocean)).toBe(true)
    expect(appearance.prefs.mode).toBe('system')
    expect(await appearance.setMode('dark')).toBe(true)
    expect(appearance.scheme).toBe('dark')
    expect(appearance.colors.canvas).toBe('#0b1526')
    expect(await appearance.setMode('light')).toBe(true)
    media.matches = true
    media.dispatchEvent(new Event('change'))
    expect(appearance.scheme).toBe('light')
    stop()
  })

  it('保存等待期间不切换或重复写入，失败时保留当前主题', async () => {
    let fail!: (reason: string) => void
    const pendingSave = new Promise<void>((_, reject) => { fail = reject })
    vi.mocked(invoke).mockReturnValueOnce(pendingSave)
    const appearance = useAppearance()
    const pending = appearance.select(ocean)
    expect(appearance.saving).toBe(true)
    expect(appearance.scheme).toBe('light')
    expect(await appearance.upsert(custom)).toBe(false)
    expect(invoke).toHaveBeenCalledOnce()

    fail('磁盘不可写')
    expect(await pending).toBe(false)
    expect(appearance.saving).toBe(false)
    expect(appearance.prefs.dark).toBe('shici-dark')
    expect(appearance.error).toContain('保存外观设置失败')
    expect(await appearance.select(ocean)).toBe(true)
    expect(appearance.prefs.dark).toBe('ocean')
    expect(appearance.scheme).toBe('dark')
    expect(appearance.error).toBe('')
  })

  it('新增与覆盖自动选中，修改分组和删除选中项都回退原分组', async () => {
    const appearance = useAppearance()
    expect(await appearance.upsert(custom)).toBe(true)
    expect(appearance.prefs.light).toBe(custom.id)
    expect(appearance.colors.accent).toBe('#123ABC')

    const updated = { ...custom, base: 'dusk', name: '已重命名' }
    expect(await appearance.upsert(updated)).toBe(true)
    expect(appearance.prefs).toEqual({
      mode: 'dark', light: 'shici-light', dark: custom.id, custom: [updated],
    })
    expect(appearance.colors.canvas).toBe('#191624')

    expect(await appearance.remove(custom.id)).toBe(true)
    expect(appearance.prefs).toEqual({
      mode: 'dark', light: 'shici-light', dark: 'shici-dark', custom: [],
    })
    expect(appearance.colors.canvas).toBe('#101917')
  })

  it('恢复日间模式和两组选项，保留自定义主题的覆盖值', async () => {
    const appearance = useAppearance()
    await appearance.upsert(custom)
    await appearance.select(ocean)
    expect(await appearance.reset()).toBe(true)
    expect(invoke).toHaveBeenLastCalledWith('save_appearance', {
      draft: { mode: 'light', light: 'shici-light', dark: 'shici-dark', custom: [custom] },
    })
    expect(appearance.colors).toEqual(presets[0].colors)
  })
})
