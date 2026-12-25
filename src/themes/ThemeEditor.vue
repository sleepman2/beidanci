<script setup lang="ts">
import { Check, RotateCcw, X } from 'lucide-vue-next'
import { computed, nextTick, onBeforeUnmount, onMounted, reactive, ref } from 'vue'
import { cssVariables, isThemeColor, palette, parseTheme, schemeOf, useAppearance, type ThemeFile } from './index'
import { colorLabels, presets, type ColorKey, type Palette, type Scheme } from './presets'
import ThemePreview from './ThemePreview.vue'

const props = defineProps<{
  /** 按新建、复制、导入或编辑显示对应标题。 */
  title: string
  /** 从内置或自定义主题初始化独立草稿。 */
  initial: ThemeFile
  /** 编辑已有主题时沿用其标识。 */
  editingId?: string
}>()

const emit = defineEmits<{
  /** 用户取消或成功保存后由外观页卸载弹窗。 */
  close: []
}>()

/** 通过外观 store 保存草稿并获得失败原因。 */
const appearance = useAppearance()
/** 同一弹窗内可输入尚未完成的十六进制颜色。 */
const draft = reactive<ThemeFile>({
  name: props.initial.name,
  base: props.initial.base,
  colors: { ...props.initial.colors },
})
/** 新建失败后重试沿用同一标识。 */
let id = props.editingId
/** 由原生弹窗管理遮罩和焦点。 */
const dialog = ref<HTMLDialogElement>()
/** 名称无效时将焦点移到名称输入框。 */
const nameInput = ref<HTMLInputElement>()
/** 保存失败后将键盘焦点交还提交按钮。 */
const saveButton = ref<HTMLButtonElement>()
/** 请求未结束时锁住表单和关闭操作。 */
const submitting = ref(false)
/** 显示输入校验或当前请求失败的原因。 */
const feedback = ref('')
/** 颜色分组便于按页面用途查找。 */
const colorGroups = [
  { label: '页面与文字', keys: ['canvas', 'paper', 'soft', 'subtle', 'line', 'ink', 'secondaryInk', 'muted'] },
  { label: '按钮与反馈', keys: ['accent', 'accentHover', 'onAccent', 'error', 'errorBg', 'reviewInk', 'reviewBg'] },
  { label: '图表与插画', keys: ['chartLearn', 'chartReview', 'heroBg', 'heroOverlay', 'heroText'] },
] satisfies Array<{ label: string; keys: ColorKey[] }>
/** 根据基础主题的明暗分组排列选择项。 */
const baseGroups = [
  { label: '日间', presets: presets.filter(preset => preset.scheme === 'light') },
  { label: '夜间', presets: presets.filter(preset => preset.scheme === 'dark') },
]
/** 供预览过滤和提交校验遍历全部颜色。 */
const keys = Object.keys(colorLabels) as ColorKey[]
/** 继承色随基础主题切换，显式覆盖的颜色继续沿用。 */
const baseColors = computed(() => presets.find(preset => preset.id === draft.base)!.colors)
/** 通过基础主题决定预览的明暗。 */
const scheme = computed<Scheme>(() => schemeOf(draft))
/** 输入未完成时，预览使用继承色并保留输入框内容。 */
const overrides = computed(() => {
  const colors: Partial<Palette> = {}
  for (const key of keys) {
    const value = draft.colors[key]?.trim()
    // 用户指定的颜色即使与基础色相同，也应在以后换底色时保留。
    if (isThemeColor(value)) colors[key] = value
  }
  return colors
})
/** 缩略图始终收到一套完整且有效的配色。 */
const preview = computed(() => palette({ name: draft.name, base: draft.base, colors: overrides.value }))

onMounted(() => dialog.value?.showModal())
onBeforeUnmount(() => dialog.value?.close())

/** 取消只丢弃本次草稿，请求在途时保留弹窗。 */
function requestClose() {
  if (!submitting.value) emit('close')
}

/** 空白色值恢复继承，其他输入必须符合颜色协议。 */
function invalid(value?: string) {
  const color = value?.trim()
  return Boolean(color && !isThemeColor(color))
}

/** 保留十六进制输入的中间状态，供用户继续编辑。 */
function setColor(key: ColorKey, event: Event) {
  draft.colors[key] = (event.currentTarget as HTMLInputElement).value
}

/** 完成输入后，空白色值重新显示继承色。 */
function inheritIfBlank(key: ColorKey) {
  if (!draft.colors[key]?.trim()) delete draft.colors[key]
}

/** 校验并保存覆盖值，失败时将 store 的错误留在弹窗内。 */
async function submit() {
  if (submitting.value || appearance.saving) return
  feedback.value = ''

  const invalidKey = keys.find(key => invalid(draft.colors[key]))
  if (invalidKey) {
    feedback.value = '「' + colorLabels[invalidKey] + '」请输入 #RRGGBB 格式的颜色。'
    dialog.value?.querySelector<HTMLInputElement>('#theme-hex-' + invalidKey)?.focus()
    return
  }

  let theme: ThemeFile
  try {
    theme = parseTheme({ name: draft.name, base: draft.base, colors: overrides.value })
  } catch (error) {
    feedback.value = error instanceof Error ? error.message : '主题内容无效。'
    nameInput.value?.focus()
    return
  }

  id ??= crypto.randomUUID()
  submitting.value = true
  try {
    if (await appearance.upsert({ ...theme, id })) emit('close')
    else feedback.value = appearance.error || '保存主题失败，请重试。'
  } finally {
    submitting.value = false
  }
  if (feedback.value) {
    await nextTick()
    saveButton.value?.focus()
  }
}
</script>

<template>
  <dialog ref="dialog" class="theme-dialog" aria-labelledby="theme-editor-title" @cancel.prevent="requestClose">
    <form class="theme-form" novalidate @submit.prevent="submit">
      <header class="editor-head">
        <h2 id="theme-editor-title">{{ title }}</h2>
        <button class="icon-btn" type="button" aria-label="关闭" :disabled="submitting" @click="requestClose">
          <X :size="20" aria-hidden="true" />
        </button>
      </header>

      <div class="editor-scroll">
        <fieldset class="editor-fields" :disabled="submitting">
          <div class="editor-basics">
            <label class="editor-field">
              <span>主题名称</span>
              <input ref="nameInput" v-model="draft.name" type="text" required autofocus placeholder="输入主题名称" />
            </label>
            <label class="editor-field">
              <span>基础主题</span>
              <select v-model="draft.base">
                <optgroup v-for="group in baseGroups" :key="group.label" :label="group.label">
                  <option v-for="preset in group.presets" :key="preset.id" :value="preset.id">{{ preset.name }}</option>
                </optgroup>
              </select>
            </label>
          </div>

          <div class="editor-body">
            <section class="editor-preview" aria-labelledby="editor-preview-title">
              <h3 id="editor-preview-title">实时预览</h3>
              <ThemePreview :colors="preview" :scheme="scheme" />
              <div class="sample" :style="cssVariables(preview)">
                <span class="sample-review">复习</span>
                <strong lang="en">harbor</strong>
                <small lang="en">/ˈhɑːrbər/</small>
                <span class="sample-answer"><Check :size="15" />n. 港湾</span>
                <span class="sample-error"><X :size="15" />n. 小径</span>
              </div>
            </section>

            <div class="color-groups">
              <fieldset v-for="group in colorGroups" :key="group.label" class="color-group">
                <legend>{{ group.label }}</legend>
                <div v-for="key in group.keys" :key="key" class="color-row">
                  <label :for="'theme-hex-' + key">{{ colorLabels[key] }}</label>
                  <input class="color-picker" type="color" :value="preview[key]"
                    :aria-label="'选择' + colorLabels[key]" @input="setColor(key, $event)" />
                  <input :id="'theme-hex-' + key" class="color-hex" type="text"
                    autocomplete="off" spellcheck="false" :aria-invalid="invalid(draft.colors[key])"
                    :value="draft.colors[key] ?? baseColors[key].toUpperCase()"
                    @input="setColor(key, $event)" @blur="inheritIfBlank(key)" />
                  <button class="icon-btn inherit-color" type="button" :disabled="draft.colors[key] === undefined"
                    :aria-label="colorLabels[key] + '恢复继承'" title="恢复继承" @click="delete draft.colors[key]">
                    <RotateCcw :size="14" aria-hidden="true" />
                  </button>
                </div>
              </fieldset>
            </div>
          </div>
        </fieldset>
      </div>

      <footer class="editor-foot">
        <p v-if="feedback" class="editor-error" role="alert">{{ feedback }}</p>
        <div class="editor-actions">
          <button class="secondary" type="button" :disabled="submitting" @click="requestClose">取消</button>
          <button ref="saveButton" class="primary" type="submit" :disabled="submitting || appearance.saving">
            {{ submitting ? '保存中…' : '保存主题' }}
          </button>
        </div>
      </footer>
    </form>
  </dialog>
</template>

<style scoped>
.theme-dialog {
  inline-size: min(48rem, calc(100% - 2rem));
  max-block-size: calc(100% - 2rem);
  padding: 0;
  overflow: hidden;
  border: 1px solid var(--line);
  border-radius: 1rem;
  background: var(--paper);
  color: var(--ink);
  box-shadow: 0 1.25rem 4rem rgb(15 38 31 / 16%);
}

.theme-dialog::backdrop {
  background: rgb(18 42 35 / 42%);
}

.theme-form {
  --editor-padding: clamp(0.875rem, 4vw, 1.5rem);
  display: grid;
  grid-template-rows: auto minmax(0, 1fr) auto;
  max-block-size: calc(100dvh - 2rem - 2px);
}

.editor-head,
.editor-actions {
  display: flex;
  align-items: center;
  gap: 0.625rem;
}

.editor-head {
  justify-content: space-between;
  padding: 0.625rem var(--editor-padding);
  border-block-end: 1px solid var(--line);
}

.editor-head h2 {
  margin: 0;
  font-size: 1.25rem;
}

.editor-scroll {
  min-block-size: 0;
  padding: 1rem var(--editor-padding);
  overflow: auto;
  overscroll-behavior: contain;
}

.editor-fields,
.color-group {
  min-inline-size: 0;
  margin: 0;
  padding: 0;
  border: 0;
}

.editor-fields {
  display: grid;
  gap: 1rem;
}

.editor-basics,
.editor-body {
  display: grid;
  grid-template-columns: repeat(2, minmax(0, 1fr));
  align-items: start;
  gap: 1rem;
}

.editor-body {
  grid-template-columns: minmax(0, 0.85fr) minmax(0, 1.15fr);
}

.editor-field {
  display: grid;
  gap: 0.375rem;
  min-inline-size: 0;
  font-size: 0.875rem;
  font-weight: 600;
}

.editor-field :is(input, select),
.color-hex {
  inline-size: 100%;
  min-block-size: 2.5rem;
  padding: 0.45rem 0.625rem;
  border: 1px solid var(--line);
  border-radius: 0.5rem;
  background: var(--paper);
  color: var(--ink);
  font: inherit;
  font-weight: 400;
}

.editor-field input::placeholder {
  color: var(--muted);
}

.editor-preview {
  display: grid;
  gap: 0.55rem;
}

/* 用词义和答题反馈示例预览文字对比度。 */
.sample {
  display: grid;
  gap: 0.55rem;
  margin-top: 0.4rem;
  padding: 1rem;
  border: 1px solid var(--line);
  border-radius: 0.75rem;
  background: var(--paper);
  color: var(--ink);
  text-align: center;
}
.sample strong { font-size: 1.65rem; }
.sample small { margin: -0.4rem 0 0.35rem; }
.sample-review {
  justify-self: center;
  padding: 0.15rem 0.65rem;
  border-radius: 1rem;
  color: var(--review-ink);
  background: var(--review-bg);
  font-size: 0.8rem;
}
.sample-answer, .sample-error {
  display: flex;
  align-items: center;
  gap: 0.5rem;
  padding: 0.5rem 0.75rem;
  border: 1px solid var(--accent);
  border-radius: 0.5rem;
  background: var(--soft);
  font-size: 0.9rem;
}
.sample-answer svg { color: var(--accent); }
.sample-error { color: var(--error); border-color: var(--error); background: var(--error-bg); }

.editor-preview h3,
.color-group legend {
  margin: 0;
  padding: 0;
  font-size: 0.875rem;
  font-weight: 600;
}

.color-groups {
  display: grid;
  gap: 1rem;
}

.color-row {
  display: grid;
  grid-template-columns: minmax(0, 1fr) 2rem 5.7rem 1.85rem;
  align-items: center;
  gap: 0.4rem;
  min-block-size: 2.5rem;
  font-size: 0.8125rem;
}

.color-row:first-of-type {
  margin-block-start: 0.35rem;
}

.color-row label {
  overflow-wrap: anywhere;
}

.color-picker {
  inline-size: 2rem;
  block-size: 1.85rem;
  padding: 2px;
  border: 1px solid var(--line);
  border-radius: 0.45rem;
  background: var(--paper);
  cursor: pointer;
}

.color-picker::-webkit-color-swatch-wrapper {
  padding: 0;
}

.color-picker::-webkit-color-swatch {
  border: 0;
  border-radius: 0.25rem;
}

.color-hex {
  min-block-size: 1.95rem;
  padding: 0.2rem 0.4rem;
  font: 0.875rem Consolas, monospace;
}

.color-hex[aria-invalid='true'] {
  border-color: var(--error);
}

.inherit-color {
  inline-size: 1.85rem;
  block-size: 1.85rem;
}

.inherit-color:disabled {
  opacity: 0.3;
}

.editor-foot {
  display: grid;
  gap: 0.5rem;
  padding: 0.625rem var(--editor-padding);
  border-block-start: 1px solid var(--line);
}

.editor-actions {
  justify-content: flex-end;
}

.editor-error {
  max-block-size: min(4rem, 20dvh);
  margin: 0;
  overflow: auto;
  color: var(--error);
  font-size: 0.875rem;
  overflow-wrap: anywhere;
}

@media (min-width: 41rem) and (min-height: 30rem) {
  .editor-preview {
    position: sticky;
    inset-block-start: 0;
    padding-block-end: 0.25rem;
    background: var(--paper);
  }
}

@media (max-width: 40.99rem) {
  .editor-body {
    grid-template-columns: minmax(0, 1fr);
  }

  .editor-preview {
    inline-size: min(100%, 22rem);
  }
}

@media (max-width: 40.99rem), (max-height: 41rem) {
  .sample { display: none; }
}
</style>
