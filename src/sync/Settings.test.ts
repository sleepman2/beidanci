import { readFileSync } from 'node:fs'
import * as Vue from 'vue'
import { compileScript, compileTemplate, parse } from 'vue/compiler-sfc'
import { it, expect, vi } from 'vitest'
import Settings from './Settings.vue'
import type { Config } from './types'

/** 默认测试环境编译的是服务端模板，另外编译客户端模板来驱动真实表单。 */
const filename = 'Settings.vue'
/** 源模板与脚本绑定取自同一组件文件。 */
const file = readFileSync(new URL('./Settings.vue', import.meta.url), 'utf8')
const { descriptor } = parse(file, { filename })
const { bindings } = compileScript(descriptor, { id: filename })
const { code } = compileTemplate({
  source: descriptor.template!.content, filename, id: filename,
  compilerOptions: { mode: 'function', bindingMetadata: bindings },
})
/** 复用组件原有的 setup，同时用客户端渲染函数驱动输入。 */
const component = Object.assign({}, Settings, { render: new Function('Vue', code)(Vue) })
const { createRenderer, h, nextTick, ref, ssrContextKey } = Vue

/** WebDAV 表单和历史的初始目标，凭据字段始终由用户输入。 */
const targetA = {
  config: {
    kind: 'webdav' as const, endpoint: 'https://a.example.test', username: 'account',
    region: 'us-east-1', bucket: '', userAgent: '', repo: '', branch: 'main', path: 'beidanci',
    startup: true, exit: true, hide: true, show: true,
  },
  configured: true, hasSecret: true, pending: 0, lastSync: null,
  configRevision: 0, history: [{ id: '12345678-target-a', at: 1 }],
}

/** 第一次保存后回读的新目标。 */
const targetB = { ...targetA, config: { ...targetA.config, endpoint: 'https://b.example.test' }, configRevision: 1 }

/** Node 环境中的最小渲染节点，用真实组件和 Vue 的表单指令验证回显。 */
class Element {
  /** 当前节点的直接子元素。 */
  children: Element[] = []
  /** 渲染器写入的表单属性与事件。 */
  props: Record<string, unknown> = {}
  /** 用于将输入事件送入 Vue 的表单指令。 */
  listeners: Record<string, (event: { target: Element }) => void> = {}
  /** 由 Vue 表单指令读写的输入值。 */
  value = ''
  /** 单选按钮的勾选状态。 */
  checked = false
  /** 为渲染器提供节点所属的父元素。 */
  parentNode: Element | null = null
  /** 标记渲染标签，供测试定位输入和表单。 */
  constructor(readonly tag: string) {}
  /** 注册 Vue 表单指令的输入监听器。 */
  addEventListener(name: string, listener: (event: { target: Element }) => void) {
    this.listeners[name] = listener
  }
  /** 此渲染器的元素没有浏览器焦点。 */
  getRootNode() { return this }
  /** 卸载时原生对话框会主动关闭。 */
  close() {}
  /** 在渲染结果中查找当前测试操作的表单节点。 */
  find(match: (node: Element) => boolean): Element | undefined {
    if (match(this)) return this
    for (const child of this.children) {
      const found = child.find(match)
      if (found) return found
    }
  }
  /** 模拟用户输入，并等待 Vue 刷新表单。 */
  async input(value: string) {
    this.value = value
    this.listeners.input({ target: this })
    await nextTick()
  }
  /** 模拟单选按钮或复选框切换。 */
  async change(checked: boolean) {
    this.checked = checked
    this.listeners.change({ target: this })
    await nextTick()
  }
}

/** 用内存节点承接真实 Settings.vue 的挂载、更新和卸载。 */
const renderer = createRenderer<Element, Element>({
  createElement: tag => new Element(tag),
  createText: () => new Element('#text'),
  createComment: () => new Element('#comment'),
  setText: () => {},
  setElementText: node => { node.children = [] },
  parentNode: node => node.parentNode,
  nextSibling: node => node.parentNode?.children[node.parentNode.children.indexOf(node) + 1] ?? null,
  patchProp: (node, key, _old, value) => {
    node.props[key] = value
    // Vue 的 v-model 从元素实例读取值与勾选状态，测试节点需同步到自身。
    if (key === 'value') (node as unknown as { _value?: unknown })._value = value
    if (key === 'checked') node.checked = value
  },
  /** 保持 Vue 插入和移动表单节点时的顺序。 */
  insert(node, parent, anchor) {
    if (node.parentNode) node.parentNode.children.splice(node.parentNode.children.indexOf(node), 1)
    parent.children.splice(anchor ? parent.children.indexOf(anchor) : parent.children.length, 0, node)
    node.parentNode = parent
  },
  /** 卸载时从父节点移除表单元素。 */
  remove(node) {
    const parent = node.parentNode
    if (parent) parent.children.splice(parent.children.indexOf(node), 1)
    node.parentNode = null
  },
})

it('等值刷新和保存失败保留表单，重新进入后回填真实保存的新目标', async () => {
  vi.stubGlobal('Document', class {})
  vi.stubGlobal('ShadowRoot', class {})
  const state = ref(targetA)
  const busy = ref(false)
  const failed = ref(false)
  const visible = ref(true)
  const settings = ref<{ hasUnsavedChanges: boolean }>()
  const submitted = vi.fn(() => { busy.value = true })
  const root = new Element('root')
  const app = renderer.createApp({
    render: () => visible.value ? h(component, {
      state: state.value, busy: busy.value, failed: failed.value, message: '', history: state.value.history,
      ref: settings, onSave: submitted,
    }) : null,
  })
  app.provide(ssrContextKey, {})
  app.mount(root)
  /** 每次操作都从当前挂载的真实输入框取值。 */
  const endpoint = () => root.find(node => node.props.inputmode === 'url')!
  /** 比对临时密钥是否在正确的时机清空。 */
  const secret = () => root.find(node => node.props.maxlength === '4096')!
  /** 模拟表单提交，保留 Vue 原有的阻止默认行为指令。 */
  const submit = () => (root.find(node => node.tag === 'form')!.props.onSubmit as (event: object) => void)({ preventDefault() {} })

  try {
    await endpoint().input(targetB.config.endpoint)
    await secret().input('fixture-secret')
    submit()
    expect(submitted).toHaveBeenLastCalledWith(targetB.config, 'fixture-secret')
    visible.value = false
    await nextTick()
    visible.value = true
    await nextTick()
    expect(endpoint().value).toBe(targetA.config.endpoint)
    state.value = targetB
    busy.value = false
    await nextTick()
    expect(endpoint().value).toBe(targetB.config.endpoint)
    expect(secret().value).toBe('')
    expect(settings.value?.hasUnsavedChanges).toBe(false)

    await endpoint().input('https://draft.example.test')
    expect(settings.value?.hasUnsavedChanges).toBe(true)
    await endpoint().input(targetB.config.endpoint)
    expect(settings.value?.hasUnsavedChanges).toBe(false)
    await secret().input('fixture-secret')
    expect(settings.value?.hasUnsavedChanges).toBe(true)
    await endpoint().input('https://draft.example.test')
    submit()
    expect(settings.value?.hasUnsavedChanges).toBe(false)

    state.value = { ...targetB, config: { ...targetB.config }, pending: 1 }
    await nextTick()
    busy.value = false
    failed.value = true
    await nextTick()
    expect(settings.value?.hasUnsavedChanges).toBe(true)
    expect(secret().value).toBe('fixture-secret')
    expect(endpoint().value).toBe('https://draft.example.test')

    await endpoint().input(targetB.config.endpoint)
    // 仅更新凭据时配置字段等值，但保存回读仍应清空临时凭据。
    submit()
    await nextTick()
    state.value = { ...targetB, configRevision: 2 }
    busy.value = false
    await nextTick()
    expect(secret().value).toBe('')
    expect(settings.value?.hasUnsavedChanges).toBe(false)
  } finally {
    app.unmount()
    vi.unstubAllGlobals()
  }
})

it('新 S3 配置预填默认客户端标识，清空和修改都按输入提交', async () => {
  vi.stubGlobal('Document', class {})
  vi.stubGlobal('ShadowRoot', class {})
  const state = ref<Omit<typeof targetA, 'config'> & { config: Config }>(targetA)
  const busy = ref(false)
  const failed = ref(false)
  const saved = vi.fn(() => { busy.value = true })
  const root = new Element('root')
  const app = renderer.createApp({
    render: () => h(component, {
      state: state.value, busy: busy.value, failed: failed.value, message: '', history: state.value.history, onSave: saved,
    }),
  })
  app.provide(ssrContextKey, {})
  app.mount(root)
  /** 服务类型单选按钮按 value 定位。 */
  const provider = (kind: string) => root.find(node => node.tag === 'input' && node.props.value === kind)!
  /** 客户端标识输入框由静态最大长度属性定位。 */
  const field = () => root.find(node => node.tag === 'input' && node.props.maxlength === '512')!
  /** 模拟表单提交并保留阻止默认行为指令。 */
  const submit = () => (root.find(node => node.tag === 'form')!.props.onSubmit as (event: object) => void)({ preventDefault() {} })
  try {
    await nextTick()
    await provider('s3').change(true)
    expect(field().value).toBe('rclone/v1.6')
    submit()
    expect(saved).toHaveBeenLastCalledWith(expect.objectContaining({ kind: 's3', userAgent: 'rclone/v1.6' }), '')
    busy.value = false
    await field().input('  rclone/v1.68.0  ')
    submit()
    expect(saved).toHaveBeenLastCalledWith(expect.objectContaining({ kind: 's3', userAgent: 'rclone/v1.68.0' }), '')
    busy.value = false
    await field().input('')
    submit()
    expect(saved).toHaveBeenLastCalledWith(expect.objectContaining({ kind: 's3', userAgent: '' }), '')
    // 已保存的空值回显为空，不被前端默认值覆盖。
    state.value = { ...state.value, config: { ...state.value.config, kind: 's3' as const, userAgent: '' }, configRevision: 1 }
    busy.value = false
    await nextTick()
    expect(field().value).toBe('')
  } finally {
    app.unmount()
    vi.unstubAllGlobals()
  }
})
