<script setup lang="ts">
import { BookOpen, FileUp, X } from 'lucide-vue-next'
import { computed, onBeforeUnmount, onMounted, reactive, ref, shallowRef } from 'vue'
import { parseBook } from '../importer'
import sampleUrl from '../assets/example-book.json?url&no-inline'
import type { Task, TaskForm, Word } from '../model'

const props = defineProps<{
  /** 已有任务进入编辑模式，空值进入新建模式。 */
  task: Task | null
  /** 由调用方标记持久化中的请求。 */
  busy: boolean
  /** 由调用方提供持久化失败的反馈。 */
  error: string
  /** 从首页的示例词本入口新建时，打开即加载内置词本。 */
  sample?: boolean
}>()

const emit = defineEmits<{
  /** 由调用方卸载弹窗并返回原界面。 */
  close: []
  /** 编辑时保留原书名，并用空词条列表表示只更新任务配置。 */
  save: [form: TaskForm, book: string, words: Word[]]
}>()

/** 每组词数选项。 */
const batchSizes = [10, 15, 20]
/** 表单在弹窗内保留，便于保存失败后修正或重试。 */
const draft = reactive<TaskForm>({
  name: props.task?.name ?? '',
  batch: props.task?.batch ?? 15,
  random: props.task?.random ?? false,
  spelling: props.task?.spelling ?? false,
})

/** 原生弹窗负责焦点、遮罩以及 Escape 行为。 */
const dialog = ref<HTMLDialogElement | null>(null)
/** 文件选择按钮打开实际的文件输入。 */
const fileInput = ref<HTMLInputElement | null>(null)
/** 词本名与词条同时由解析结果更新。 */
const imported = shallowRef<{
  /** 用于显示和保存的书名。 */
  name: string
  /** 解析器校验并去重后的词条。 */
  words: Word[]
} | null>(null)
/** 读取期间锁定导入操作，避免两个结果相互覆盖。 */
const reading = ref(false)
/** 显示文件读取或词本格式错误。 */
const importError = ref('')
/** 名称有效且词本已就绪时才可提交。 */
const canSave = computed(() => Boolean(draft.name.trim() && (props.task || imported.value)))

onMounted(() => {
  dialog.value?.showModal()
  if (!props.task && props.sample) void loadExample()
})
onBeforeUnmount(() => dialog.value?.close())

/** 读取外部词本并复用导入器校验，成功后才更新词本信息。 */
async function loadBook(name: string, read: () => Promise<string>) {
  reading.value = true
  imported.value = null
  importError.value = ''

  try {
    const words = parseBook(await read())
    imported.value = { name, words }
    if (!draft.name.trim()) draft.name = name
  } catch (error) {
    importError.value = error instanceof Error ? error.message : '无法读取词本'
  } finally {
    reading.value = false
  }
}

/** 使用文件名作为默认书名，并允许重选同一个文件。 */
async function selectFile(event: Event) {
  const input = event.currentTarget as HTMLInputElement
  const file = input.files?.[0]
  input.value = ''
  if (file) await loadBook(file.name.replace(/\.jsonl?$/i, '').trim() || file.name, () => file.text())
}

/** 按需加载示例词本，与导入本地文件共用校验。 */
async function loadExample() {
  await loadBook('英语示例词本', async () => {
    const response = await fetch(sampleUrl)
    if (!response.ok) throw new Error('无法读取内置词本')
    return response.text()
  })
}

/** 保存期间保留窗口，避免关闭后丢失失败信息。 */
function requestClose() {
  if (!props.busy) emit('close')
}

/** 提交归一化的任务名称和对应模式的词本数据。 */
function submit() {
  const book = props.task ? { name: props.task.book, words: [] } : imported.value
  const name = draft.name.trim()
  if (props.busy || reading.value || !name || !book) return
  emit('save', { ...draft, name }, book.name, book.words)
}
</script>

<template>
  <dialog ref="dialog" class="task-dialog" aria-labelledby="task-editor-title" @cancel.prevent="requestClose">
    <form class="task-form" @submit.prevent="submit">
      <header class="task-header">
        <h2 id="task-editor-title">{{ task ? '编辑任务' : '新建任务' }}</h2>
        <button class="icon-btn" type="button" aria-label="关闭" :disabled="busy" @click="requestClose">
          <X :size="20" aria-hidden="true" />
        </button>
      </header>

      <fieldset class="task-fields" :disabled="busy">
        <label class="task-field">
          <span>任务名称</span>
          <input v-model="draft.name" type="text" placeholder="输入任务名称" required autofocus />
        </label>

        <section class="book-panel" aria-labelledby="task-book-title">
          <h3 id="task-book-title"><BookOpen :size="17" aria-hidden="true" /> 词本</h3>
          <p v-if="task" class="book-name">{{ task.book }}</p>
          <template v-else>
            <div class="book-actions">
              <input ref="fileInput" hidden type="file" accept=".json,.jsonl" @change="selectFile" />
              <button class="secondary" type="button" :disabled="reading" @click="fileInput?.click()">
                <FileUp :size="16" aria-hidden="true" /> 选择文件
              </button>
              <button class="secondary" type="button" :disabled="reading" @click="loadExample">加载示例词本</button>
            </div>
            <p v-if="reading" class="book-detail" role="status">正在读取词本…</p>
            <div v-else-if="imported" class="book-summary" role="status">
              <p class="book-name">{{ imported.name }}</p>
              <p class="book-detail">{{ imported.words.length }} 个有效单词</p>
            </div>
            <p v-else-if="!importError" class="book-detail">支持 JSON 和 JSONL 格式</p>
            <p v-if="importError" class="task-error" role="alert">{{ importError }}</p>
          </template>
        </section>

        <div class="study-options">
          <label class="task-field">
            <span>每组词数</span>
            <select v-model="draft.batch">
              <option v-for="size in batchSizes" :key="size" :value="size">{{ size }} 词</option>
            </select>
          </label>
          <label class="task-field">
            <span>学习顺序</span>
            <select v-model="draft.random">
              <option :value="false">按词本顺序</option>
              <option :value="true">随机抽取</option>
            </select>
          </label>
        </div>

        <label class="spelling-option">
          <input v-model="draft.spelling" type="checkbox" />
          <span>开启拼写测试</span>
        </label>
      </fieldset>

      <p v-if="error" class="task-error" role="alert">{{ error }}</p>

      <footer class="task-actions">
        <button class="secondary" type="button" :disabled="busy" @click="requestClose">取消</button>
        <button class="primary" type="submit" :disabled="busy || reading || !canSave">
          {{ busy ? '保存中…' : task ? '保存修改' : '创建任务' }}
        </button>
      </footer>
    </form>
  </dialog>
</template>

<style scoped>
.task-dialog {
  box-sizing: border-box;
  inline-size: min(32rem, calc(100% - 2rem));
  max-block-size: calc(100% - 2rem);
  padding: 0;
  border: 1px solid var(--line);
  border-radius: 1rem;
  background: var(--paper);
  color: var(--ink);
  box-shadow: 0 1.25rem 4rem rgb(15 38 31 / 16%);
}

.task-dialog::backdrop {
  background: rgb(18 42 35 / 42%);
}

.task-form {
  display: grid;
  gap: 1.125rem;
  padding: clamp(1rem, 4vw, 1.5rem);
}

.task-header,
.task-actions,
.book-actions,
.spelling-option {
  display: flex;
  align-items: center;
  gap: 0.625rem;
}

.task-header { justify-content: space-between; }
.task-header h2 { margin: 0; font-size: 1.25rem; }
.task-actions { justify-content: flex-end; flex-wrap: wrap; }

.task-fields {
  display: grid;
  gap: 1rem;
  min-inline-size: 0;
  margin: 0;
  padding: 0;
  border: 0;
}

.task-field {
  display: grid;
  gap: 0.375rem;
  min-inline-size: 0;
  font-size: 0.875rem;
  font-weight: 600;
}

.task-field input,
.task-field select {
  box-sizing: border-box;
  inline-size: 100%;
  min-block-size: 2.625rem;
  padding: 0.5rem 0.65rem;
  border: 1px solid var(--line);
  border-radius: 0.5rem;
  background: var(--paper);
  color: var(--ink);
  font: inherit;
  font-weight: 400;
}

.task-field input::placeholder { color: var(--muted); }
.task-field :is(input, select):focus-visible {
  outline: 2px solid var(--accent);
  outline-offset: 1px;
}

.book-panel {
  display: grid;
  gap: 0.625rem;
  min-inline-size: 0;
  padding: 0.875rem;
  border: 1px solid var(--line);
  border-radius: 0.75rem;
  background: var(--soft);
}

.book-panel h3 {
  display: flex;
  align-items: center;
  gap: 0.375rem;
  margin: 0;
  color: var(--accent);
  font-size: 0.875rem;
}

.book-actions { flex-wrap: wrap; }
.book-name, .book-detail { margin: 0; overflow-wrap: anywhere; }
.book-name { font-weight: 600; }
.book-summary { display: grid; gap: 0.125rem; }
.book-detail { color: var(--muted); font-size: 0.8125rem; }

.study-options {
  display: grid;
  grid-template-columns: repeat(2, minmax(0, 1fr));
  gap: 0.75rem;
}

.spelling-option { inline-size: fit-content; font-size: 0.875rem; }
.spelling-option input { accent-color: var(--accent); }

.task-error {
  max-block-size: 8rem;
  overflow: auto;
  margin: 0;
  color: var(--error);
  font-size: 0.875rem;
  white-space: pre-wrap;
  overflow-wrap: anywhere;
}
</style>
