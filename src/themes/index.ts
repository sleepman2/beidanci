import { invoke } from '@tauri-apps/api/core'
import { getCurrentWindow } from '@tauri-apps/api/window'
import { defineStore } from 'pinia'
import { computed, ref } from 'vue'
import { colorLabels, presets } from './presets'
import type { ColorKey, Palette, Scheme } from './presets'

/** 分享文件包含主题名称、内置主题标识和用户指定的颜色。 */
export type ThemeFile = {
  /** 用户可编辑的显示名称。 */
  name: string
  /** 提供明暗分组和缺省颜色的内置主题。 */
  base: string
  /** 用户明确覆盖的颜色。 */
  colors: Partial<Palette>
}

/** 本地主题用固定标识支持重命名和重新选择。 */
export type Theme = ThemeFile & {
  /** 内置主题用预设标识，自定义主题用新生成的 UUID。 */
  id: string
}

/** 外观偏好为日间和夜间分别记住最后一次选择。 */
export type Appearance = {
  /** 手动指定明暗，或随系统切换分组。 */
  mode: Scheme | 'system'
  /** 日间组选中的主题标识。 */
  light: string
  /** 夜间组选中的主题标识。 */
  dark: string
  /** 本地保存的自定义主题。 */
  custom: Theme[]
}

/** 初始化和恢复默认共用拾词的日间和夜间主题。 */
const defaults = { mode: 'light', light: 'shici-light', dark: 'shici-dark' } as const
/** 内置主题是唯一允许继承的配色来源。 */
const presetById = new Map(presets.map(preset => [preset.id, preset]))

/** 主题文件和颜色必须是 JSON 对象。 */
function isRecord(input: unknown): input is Record<string, unknown> {
  if (typeof input !== 'object' || input === null) return false
  const proto: unknown = Object.getPrototypeOf(input)
  return proto === Object.prototype || proto === null
}

/** 编辑器和文件导入都使用六位十六进制颜色。 */
export function isThemeColor(value: unknown): value is string {
  return typeof value === 'string' && /^#[0-9a-f]{6}$/i.test(value)
}

/** 导入时由应用分配新标识，忽略文件附带的本地标识。 */
export function parseTheme(input: unknown): ThemeFile {
  if (!isRecord(input)) throw new Error('主题文件须为一个 JSON 对象。')
  const unknownKey = Object.keys(input).find(key => !['name', 'base', 'colors', 'id'].includes(key))
  if (unknownKey !== undefined) throw new Error('主题文件包含未知字段「' + unknownKey + '」。')
  // 使用与 Rust trim 一致的 Unicode 空白范围，确保保存前后名称相同。
  const name = typeof input.name === 'string' ? input.name.replace(/^\p{White_Space}+|\p{White_Space}+$/gu, '') : ''
  if (!name || [...name].length > 32) throw new Error('主题名称须为 1 到 32 个字符。')
  const { base, colors } = input
  if (typeof base !== 'string' || !presetById.has(base)) throw new Error('基础主题须为内置主题。')
  if (!isRecord(colors)) throw new Error('颜色须为主题颜色对象。')

  const overrides: Partial<Palette> = {}
  for (const [key, color] of Object.entries(colors)) {
    if (!Object.hasOwn(colorLabels, key)) throw new Error('主题包含未知颜色字段 ' + key + '。')
    if (!isThemeColor(color)) {
      throw new Error('颜色 ' + key + ' 须使用 #RRGGBB 格式。')
    }
    overrides[key as ColorKey] = color
  }
  return { name, base, colors: overrides }
}

/** 主题沿用基础预设的明暗分组，基础缺失时回退日间。 */
export function schemeOf(theme: ThemeFile): Scheme {
  return presetById.get(theme.base)?.scheme ?? defaults.mode
}

/** 补全预览和应用所需的配色，基础缺失时整套回退到默认日间。 */
export function palette(theme: ThemeFile): Palette {
  const base = presetById.get(theme.base)
  return base ? { ...base.colors, ...theme.colors } : { ...presetById.get(defaults.light)!.colors }
}

/** 应用和预览共用 CSS 变量名称。 */
export function cssVariables(colors: Palette): Record<string, string> {
  return Object.fromEntries(Object.entries(colors).map(([key, color]) => [
    '--' + key.replace(/[A-Z]/g, letter => '-' + letter.toLowerCase()), color,
  ]))
}

/** 按标识查找当前可选主题的明暗分组。 */
function themeScheme(id: string, custom: Theme[]): Scheme | undefined {
  const base = custom.find(theme => theme.id === id)?.base ?? id
  return presetById.get(base)?.scheme
}

/** 所选主题被删除、更换分组或丢失时，恢复对应组的默认主题。 */
function validSelections(draft: Appearance): Appearance {
  return {
    ...draft,
    light: themeScheme(draft.light, draft.custom) === 'light' ? draft.light : defaults.light,
    dark: themeScheme(draft.dark, draft.custom) === 'dark' ? draft.dark : defaults.dark,
  }
}

/** 共享已保存的外观偏好，并按生效的明暗分组计算整套颜色。 */
export const useAppearance = defineStore('appearance', () => {
  /** 读取完成前就提供完整的默认日间配色。 */
  const prefs = ref<Appearance>({ ...defaults, custom: [] })
  /** 避免多次提交并发写入旧偏好。 */
  const saving = ref(false)
  /** 读取和保存失败由应用的提示区显示。 */
  const error = ref('')
  /** Tauri 可用时优先用窗口实际明暗。 */
  const nativeScheme = ref<Scheme | null>(null)
  /** 原生主题不可用时使用 WebView 的系统偏好。 */
  const mediaScheme = ref<Scheme>('light')
  /** 手动模式下只采用已落库的明暗。 */
  const scheme = computed(() => prefs.value.mode === 'system'
    ? nativeScheme.value ?? mediaScheme.value
    : prefs.value.mode)
  /** 当前分组生效的完整颜色，供应用根元素使用。 */
  const colors = computed(() => {
    const id = prefs.value[scheme.value]
    const custom = prefs.value.custom.find(theme => theme.id === id)
    return custom ? palette(custom) : (presetById.get(id) ?? presetById.get(defaults[scheme.value])!).colors
  })

  /** 恢复跟随系统后再读原生窗口，避免读取先前的手动主题。 */
  async function readSystemScheme() {
    nativeScheme.value = await getCurrentWindow().theme().catch(() => null)
  }

  /** 根组件挂载时监听系统明暗，并负责清理两种监听。 */
  function watchSystemTheme(): () => void {
    const media = window.matchMedia('(prefers-color-scheme: dark)')
    let stopNative: (() => void) | undefined
    /** 订阅不可用时，WebView 偏好变化可替换原生查询的旧结果。 */
    const updateMedia = () => {
      mediaScheme.value = media.matches ? 'dark' : 'light'
      if (!stopNative) nativeScheme.value = null
    }
    updateMedia()
    media.addEventListener('change', updateMedia)
    const subscription = getCurrentWindow().onThemeChanged(({ payload }) => {
      nativeScheme.value = payload
    }).then(stop => { stopNative = stop }, () => {})

    return () => {
      media.removeEventListener('change', updateMedia)
      void subscription.then(() => stopNative?.())
    }
  }

  /** 窗口首次显示前恢复落库偏好，失败时已能使用默认配色。 */
  async function init() {
    try {
      const restored = await invoke<Appearance>('get_appearance')
      if (restored.mode === 'system') await readSystemScheme()
      prefs.value = restored
    } catch (reason) {
      error.value = '读取外观设置失败，' + String(reason)
    }
  }

  /** 共用一次完整保存，成功后才让新设置生效。 */
  async function save(draft: Appearance): Promise<boolean> {
    if (saving.value) return false
    saving.value = true
    error.value = ''
    try {
      const next = validSelections(draft)
      await invoke<void>('save_appearance', { draft: next })
      if (next.mode === 'system' && prefs.value.mode !== 'system') await readSystemScheme()
      prefs.value = next
      return true
    } catch (reason) {
      error.value = '保存外观设置失败，' + String(reason)
      return false
    } finally {
      saving.value = false
    }
  }

  /** 恢复日间和两套默认配色，保留用户的自定义主题。 */
  function reset(): Promise<boolean> {
    return save({ ...defaults, custom: prefs.value.custom })
  }

  /** 顶部快捷按钮和外观设置共用同一模式切换入口。 */
  async function setMode(mode: Appearance['mode']): Promise<boolean> {
    if (prefs.value.mode === mode) return !saving.value
    return save({ ...prefs.value, mode })
  }

  /** 选中指定分组，手动模式同时切换到该组。 */
  function selectTheme(draft: Appearance, id: string, group: Scheme): Promise<boolean> {
    return save({ ...draft, mode: draft.mode === 'system' ? 'system' : group, [group]: id })
  }

  /** 选择已有主题，跟随系统时只更新对应分组的主题标识。 */
  async function select(theme: Theme): Promise<boolean> {
    const group = themeScheme(theme.id, prefs.value.custom)
    return group ? selectTheme(prefs.value, theme.id, group) : false
  }

  /** 删除自定义主题，所选主题丢失时由保存入口回退。 */
  function remove(id: string): Promise<boolean> {
    return save({ ...prefs.value, custom: prefs.value.custom.filter(theme => theme.id !== id) })
  }

  /** 保存同标识的编辑或新增主题，并自动选中它。 */
  function upsert(theme: Theme): Promise<boolean> {
    const custom = [...prefs.value.custom]
    const index = custom.findIndex(item => item.id === theme.id)
    if (index === -1) custom.push(theme)
    else custom[index] = theme
    return selectTheme({ ...prefs.value, custom }, theme.id, schemeOf(theme))
  }

  return { prefs, scheme, colors, saving, error, init, watchSystemTheme, reset, setMode, select, remove, upsert }
})
