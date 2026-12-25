<script setup lang="ts">
import { Check, Copy, Download, FileUp, Monitor, Moon, MoreHorizontal, Pencil, Plus, RotateCcw, Sun, Trash2, X } from 'lucide-vue-next'
import { computed, nextTick, onBeforeUnmount, onMounted, ref } from 'vue'
import { palette, parseTheme, schemeOf, useAppearance, type Theme, type ThemeFile } from './index'
import { presets, type Scheme } from './presets'
import ThemeEditor from './ThemeEditor.vue'
import ThemePreview from './ThemePreview.vue'

/** 编辑器根据原主题标识区分更新和另存。 */
interface EditorSession {
  /** 弹窗标题。 */
  title: string
  /** 用于初始化表单的主题内容。 */
  initial: ThemeFile
  /** 仅编辑已有自定义主题时传入。 */
  editingId?: string
}

/** 持久化和选中回退统一由外观 store 处理。 */
const appearance = useAppearance()
/** 每种明暗分组独立记住自己的主题。 */
const schemes = [
  { id: 'light', label: '日间', icon: Sun },
  { id: 'dark', label: '夜间', icon: Moon },
] as const
/** 跟随系统在两个分组之间切换。 */
const modes = [...schemes, { id: 'system', label: '跟随系统', icon: Monitor }] as const
/** 内置卡片也使用 Theme 结构，配色从各自的基础主题继承。 */
const builtInThemes: Theme[] = presets.map(({ id, name }) => ({ id, name, base: id, colors: {} }))
/** 卡片和完整配色随主题数据更新，切换模式时可复用。 */
const groups = computed(() => {
  const themes = [...builtInThemes, ...appearance.prefs.custom]
  return schemes.map(group => ({
    ...group,
    cards: themes.filter(theme => schemeOf(theme) === group.id).map(theme => ({
      theme,
      colors: palette(theme),
      custom: theme.id !== theme.base,
    })),
  }))
})

/** 独立草稿仅在编辑器打开期间存在。 */
const editor = ref<EditorSession>()
/** 用页面按钮打开隐藏的 JSON 文件选择器。 */
const fileInput = ref<HTMLInputElement>()
/** 文件读取期间避免交叉导入或发起其他外观操作。 */
const reading = ref(false)
/** 显示文件读取和解析错误。 */
const importError = ref('')
/** 外观写入和文件读取期间暂时锁定页面操作。 */
const busy = computed(() => appearance.saving || reading.value)

/** 最近打开的卡片菜单，页面滚动时关闭以免脱离按钮。 */
let activeMenu: HTMLElement | null = null
/** 使用原生确认弹窗管理键盘焦点和遮罩。 */
const deleteDialog = ref<HTMLDialogElement>()
/** 用户确认前仅记录待删除项。 */
const pendingDelete = ref<Theme>()
/** 删除失败后保留确认弹窗和具体原因。 */
const deleteError = ref('')
/** 等待删除完成期间禁止重复提交或取消。 */
const removing = ref(false)

onMounted(() => {
  window.addEventListener('scroll', closeMovedMenu, true)
  window.addEventListener('resize', closeMenu)
})

onBeforeUnmount(() => {
  window.removeEventListener('scroll', closeMovedMenu, true)
  window.removeEventListener('resize', closeMenu)
  closeMenu()
  deleteDialog.value?.close()
})

/** 将弹出层放到按钮旁，靠近窗口底部时向上展开。 */
function positionMenu(event: MouseEvent) {
  const button = event.currentTarget as HTMLButtonElement
  const menu = button.popoverTargetElement
  if (!(menu instanceof HTMLElement) || menu.matches(':popover-open')) return

  const bounds = button.getBoundingClientRect()
  const spaceAbove = bounds.top - 12
  const spaceBelow = window.innerHeight - bounds.bottom - 12
  const above = spaceBelow < 164 && spaceAbove > spaceBelow
  menu.style.right = 'clamp(8px, ' + (window.innerWidth - bounds.right) + 'px, calc(100vw - 10rem - 8px))'
  menu.style.top = above ? 'auto' : (bounds.bottom + 4) + 'px'
  menu.style.bottom = above ? (window.innerHeight - bounds.top + 4) + 'px' : 'auto'
  menu.style.maxHeight = Math.max(0, above ? spaceAbove : spaceBelow) + 'px'
  activeMenu = menu
}

/** 关闭当前菜单并清除定位引用。 */
function closeMenu() {
  if (activeMenu?.matches(':popover-open')) activeMenu.hidePopover()
  activeMenu = null
}

/** 菜单内部可以滚动，页面滚动则让用户重新打开菜单。 */
function closeMovedMenu(event: Event) {
  if (event.target !== activeMenu) closeMenu()
}

/** 新建时从该组默认主题开始，编辑器允许更换基础主题。 */
function createTheme(scheme: Scheme) {
  const base = presets.find(preset => preset.scheme === scheme)!.id
  editor.value = { title: '新建主题', initial: { name: '', base, colors: {} } }
}

/** 复制时保留全部覆盖色，并给副本留出符合协议的名称。 */
function copyTheme(theme: Theme) {
  closeMenu()
  const name = Array.from(theme.name).slice(0, 29).join('').trimEnd() + ' 副本'
  editor.value = { title: '复制主题', initial: { name, base: theme.base, colors: theme.colors } }
}

/** 编辑和重命名共用一份草稿，提交时保留原标识。 */
function editTheme(theme: Theme) {
  closeMenu()
  editor.value = { title: '编辑主题', initial: theme, editingId: theme.id }
}

/** 导入只读取并校验主题文件，用户在编辑器保存后才新增。 */
async function importTheme(event: Event) {
  const input = event.currentTarget as HTMLInputElement
  const file = input.files?.[0]
  input.value = ''
  if (!file || busy.value) return

  reading.value = true
  importError.value = ''
  try {
    const content = await file.text()
    if (!fileInput.value) return
    const initial = parseTheme(JSON.parse(content))
    editor.value = { title: '导入主题', initial }
  } catch (error) {
    if (error instanceof SyntaxError) importError.value = '主题文件不是有效的 JSON。'
    else if (error instanceof DOMException) importError.value = '无法读取主题文件。'
    else importError.value = error instanceof Error ? error.message : '无法导入主题。'
  } finally {
    reading.value = false
  }
}

/** 分享文件保留基础标识和覆盖色，去掉本机自定义主题标识。 */
function exportTheme({ name, base, colors }: Theme) {
  closeMenu()
  const json = JSON.stringify({ name, base, colors }, null, 2) + '\n'
  const url = URL.createObjectURL(new Blob([json], { type: 'application/json' }))
  const link = document.createElement('a')
  link.href = url
  link.download = '拾词主题-' + name.replace(/[<>:"/\\|?*\u0000-\u001f]/g, '_') + '.json'
  link.click()
  // 推迟到下一轮事件循环释放下载地址。
  window.setTimeout(() => URL.revokeObjectURL(url), 0)
}

/** 打开确认弹窗，默认焦点留在取消按钮。 */
async function askToDelete(theme: Theme) {
  closeMenu()
  pendingDelete.value = theme
  deleteError.value = ''
  await nextTick()
  deleteDialog.value?.showModal()
}

/** 删除请求在途时保留确认弹窗。 */
function cancelDelete() {
  if (removing.value) return
  deleteDialog.value?.close()
  pendingDelete.value = undefined
}

/** 持久化成功后关闭弹窗，并将焦点移至仍在页上的分组按钮。 */
async function deleteTheme() {
  const theme = pendingDelete.value
  if (!theme || removing.value || appearance.saving) return

  removing.value = true
  deleteError.value = ''
  try {
    if (await appearance.remove(theme.id)) {
      deleteDialog.value?.close()
      pendingDelete.value = undefined
      document.getElementById('new-theme-' + schemeOf(theme))?.focus()
    } else {
      deleteError.value = appearance.error || '删除主题失败，请重试。'
    }
  } finally {
    removing.value = false
  }
}
</script>

<template>
  <div class="appearance-settings">
    <div class="mode-row">
      <h2 id="appearance-mode-label">颜色模式</h2>
      <div class="mode-options" role="group" aria-labelledby="appearance-mode-label">
        <button v-for="mode in modes" :key="mode.id" type="button"
          :aria-pressed="appearance.prefs.mode === mode.id" :disabled="busy" @click="appearance.setMode(mode.id)">
          <component :is="mode.icon" :size="15" aria-hidden="true" />
          {{ mode.label }}
        </button>
      </div>
      <div class="theme-tools">
        <input ref="fileInput" type="file" accept=".json,application/json" hidden @change="importTheme" />
        <button class="secondary" type="button" :disabled="busy" @click="fileInput?.click()">
          <FileUp :size="16" aria-hidden="true" />
          {{ reading ? '正在导入…' : '导入主题' }}
        </button>
        <button class="secondary" type="button" :disabled="busy" @click="appearance.reset()">
          <RotateCcw :size="16" aria-hidden="true" />
          恢复默认
        </button>
      </div>
    </div>
    <div v-if="importError" class="notice row" role="alert">
      {{ importError }}
      <button class="icon-btn" type="button" aria-label="关闭提示" @click="importError = ''"><X :size="16" /></button>
    </div>

    <section v-for="group in groups" :key="group.id" class="theme-group" :aria-labelledby="'themes-' + group.id">
      <div class="group-head">
        <h2 :id="'themes-' + group.id">
          <component :is="group.icon" :size="18" aria-hidden="true" />
          {{ group.label }}主题
        </h2>
        <button :id="'new-theme-' + group.id" class="secondary" type="button" :disabled="busy"
          :aria-label="'新建' + group.label + '主题'" @click="createTheme(group.id)">
          <Plus :size="16" aria-hidden="true" />
          新建主题
        </button>
      </div>

      <div class="theme-grid">
        <article v-for="{ theme, colors, custom } in group.cards" :key="theme.id" class="theme-card">
          <div class="theme-thumbnail">
            <div aria-hidden="true">
              <ThemePreview :colors="colors" :scheme="group.id" />
            </div>
            <button :id="'theme-' + theme.id" class="theme-select" type="button" :disabled="busy"
              :aria-pressed="appearance.prefs[group.id] === theme.id"
              :aria-label="'选择' + group.label + '主题 ' + theme.name" @click="appearance.select(theme)">
              <span v-if="appearance.prefs[group.id] === theme.id" class="theme-check" aria-hidden="true">
                <Check :size="14" :stroke-width="3" />
              </span>
            </button>
          </div>
          <div class="theme-caption">
            <label class="theme-name" :for="'theme-' + theme.id" :title="theme.name">{{ theme.name }}</label>
            <button class="icon-btn" type="button" :disabled="busy" :popovertarget="'theme-options-' + theme.id"
              :aria-label="theme.name + '的更多操作'" @click="positionMenu">
              <MoreHorizontal :size="19" aria-hidden="true" />
            </button>
            <div :id="'theme-options-' + theme.id" class="theme-menu" popover>
              <button v-if="custom" type="button" :disabled="busy" autofocus @click="editTheme(theme)">
                <Pencil :size="15" aria-hidden="true" /> 编辑
              </button>
              <button type="button" :disabled="busy" :autofocus="!custom" @click="copyTheme(theme)">
                <Copy :size="15" aria-hidden="true" /> 复制
              </button>
              <button type="button" :disabled="busy" @click="exportTheme(theme)">
                <Download :size="15" aria-hidden="true" /> 导出
              </button>
              <button v-if="custom" class="delete-action" type="button" :disabled="busy" @click="askToDelete(theme)">
                <Trash2 :size="15" aria-hidden="true" /> 删除
              </button>
            </div>
          </div>
        </article>
      </div>
    </section>

    <ThemeEditor v-if="editor" v-bind="editor" @close="editor = undefined" />

    <dialog ref="deleteDialog" class="delete-dialog" aria-labelledby="delete-theme-title"
      aria-describedby="delete-theme-description" @cancel.prevent="cancelDelete">
      <form @submit.prevent="deleteTheme">
        <h2 id="delete-theme-title">删除主题</h2>
        <p id="delete-theme-description">确定删除「{{ pendingDelete?.name }}」？</p>
        <p v-if="deleteError" class="theme-error" role="alert">{{ deleteError }}</p>
        <div class="delete-actions">
          <button class="secondary" type="button" :disabled="removing" autofocus @click="cancelDelete">取消</button>
          <button class="secondary delete-action" type="submit" :disabled="removing">
            {{ removing ? '删除中…' : '删除主题' }}
          </button>
        </div>
      </form>
    </dialog>
  </div>
</template>

<style scoped>
.appearance-settings {
  display: grid;
  gap: 1.25rem;
  min-inline-size: 0;
  container-type: inline-size;
}

.mode-row,
.group-head,
.group-head h2,
.theme-caption,
.theme-tools,
.delete-actions {
  display: flex;
  align-items: center;
}

.mode-row,
.group-head,
.theme-caption {
  justify-content: space-between;
  gap: 0.5rem;
}

.mode-row {
  justify-content: flex-start;
  gap: 1rem;
  flex-wrap: wrap;
  padding: 1rem;
  border: 1px solid var(--line);
  border-radius: 1rem;
  background: var(--paper);
}

.mode-options {
  display: inline-flex;
  gap: 0.125rem;
  max-inline-size: 100%;
  padding: 0.2rem;
  border-radius: 0.65rem;
  background: var(--subtle);
}

.mode-options button {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  gap: 0.35rem;
  min-block-size: 2rem;
  padding: 0.25rem 0.625rem;
  border-radius: 0.5rem;
  color: var(--muted);
  font-size: 0.875rem;
}

.mode-options button:enabled:hover {
  background: var(--paper);
  color: var(--ink);
}

.mode-options button[aria-pressed='true'] {
  background: var(--paper);
  color: var(--accent);
  box-shadow: 0 0 0 1px var(--line);
  font-weight: 600;
}

.theme-tools,
.delete-actions {
  justify-content: flex-end;
  flex-wrap: wrap;
  gap: 0.5rem;
}

.theme-tools {
  margin-inline-start: auto;
}

.notice { margin: 0; }

.theme-tools .secondary,
.group-head .secondary {
  min-block-size: 2.25rem;
  padding: 0.35rem 0.7rem;
  font-size: 0.875rem;
}

.theme-tools .secondary {
  padding-inline: 0.5rem;
  border-color: transparent;
  color: var(--secondary-ink);
}

.group-head .secondary {
  color: var(--accent);
}

.group-head {
  margin-block: 0.4rem 0.75rem;
}

.group-head h2 {
  gap: 0.5rem;
}

.group-head h2 svg {
  color: var(--accent);
}

.theme-grid {
  display: grid;
  grid-template-columns: repeat(4, minmax(0, 1fr));
  gap: 0.75rem 1rem;
}

.theme-card {
  min-inline-size: 0;
}

.theme-thumbnail {
  position: relative;
  display: block;
  inline-size: 100%;
  padding: 3px;
  border: 1px solid var(--line);
  border-radius: 0.9rem;
  background: var(--paper);
}

.theme-select {
  position: absolute;
  inset: 0;
  inline-size: 100%;
  border-radius: inherit;
}

.theme-thumbnail:has(.theme-select:enabled:hover),
.theme-thumbnail:has(.theme-select[aria-pressed='true']) {
  border-color: var(--accent);
}

.theme-thumbnail:has(.theme-select[aria-pressed='true']) {
  box-shadow: inset 0 0 0 1px var(--accent);
}

.theme-check {
  position: absolute;
  inset-block-start: 0.55rem;
  inset-inline-end: 0.55rem;
  display: grid;
  inline-size: 1.4rem;
  block-size: 1.4rem;
  place-items: center;
  border-radius: 50%;
  background: var(--accent);
  color: var(--on-accent);
  box-shadow: 0 0 0 2px var(--paper);
}

.theme-caption {
  padding: 0.2rem 0 0 0.25rem;
}

.theme-name {
  cursor: pointer;
  overflow: hidden;
  font-size: 0.93rem;
  font-weight: 600;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.theme-caption .icon-btn {
  inline-size: 2.1rem;
  block-size: 2rem;
}

.theme-menu,
.delete-dialog {
  border: 1px solid var(--line);
  background: var(--paper);
  color: var(--ink);
  box-shadow: 0 0.75rem 2rem rgb(15 38 31 / 16%);
}

.theme-menu {
  position: fixed;
  inset: auto;
  inline-size: 10rem;
  max-inline-size: calc(100vw - 1rem);
  margin: 0;
  padding: 0.25rem;
  overflow: auto;
  border-radius: 0.65rem;
}

.theme-menu button {
  display: flex;
  align-items: center;
  gap: 0.625rem;
  inline-size: 100%;
  min-block-size: 2.15rem;
  padding: 0.35rem 0.65rem;
  border-radius: 0.4rem;
  text-align: start;
  font-size: 0.875rem;
}

.theme-menu button:enabled:hover {
  background: var(--subtle);
}

.theme-menu button:focus-visible {
  outline-offset: -2px;
}

.delete-action,
.delete-action:enabled:hover {
  color: var(--error);
}

.secondary.delete-action:enabled:hover {
  background: var(--error-bg);
}

.delete-dialog {
  inline-size: min(26rem, calc(100% - 2rem));
  max-block-size: calc(100% - 2rem);
  padding: 1.25rem;
  border-radius: 1rem;
}

.delete-dialog::backdrop {
  background: rgb(18 42 35 / 42%);
}

.delete-dialog form {
  display: grid;
  gap: 0.875rem;
  overflow-wrap: anywhere;
}

.theme-error {
  color: var(--error);
  font-size: 0.875rem;
  overflow-wrap: anywhere;
}

@container (max-width: 39rem) {
  .mode-row {
    padding: 0.7rem;
    gap: 0.45rem;
    justify-content: space-between;
  }

  .theme-tools {
    width: 100%;
    justify-content: flex-start;
    border-top: 1px solid var(--line);
    padding-top: 0.4rem;
  }
}

@container (max-width: 36rem) {
  .theme-grid {
    grid-template-columns: repeat(2, minmax(0, 1fr));
    gap: 0.625rem 0.75rem;
  }
}

@container (max-width: 23rem) {
  .mode-row {
    padding-inline: 0.625rem;
  }

  .mode-options button {
    padding-inline: 0.4rem;
  }
}
</style>
