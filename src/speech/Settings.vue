<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref } from 'vue'
import { AudioLines, Radio, Save, Square, Volume2 } from 'lucide-vue-next'
import { invoke } from '@tauri-apps/api/core'
import { previewSpeech, speechError, speechSettingsChanged, stopSpeech } from './index'

/** 后端返回的语音设置，不包含密钥。 */
interface Preferences {
  /** 是否在学习页面启用语音服务。 */
  enabled: boolean
  /** 用户配置的兼容服务地址。 */
  baseUrl: string
  /** 用于学习发音的音色 ID。 */
  voice: string
  /** 单词语速倍数。 */
  wordSpeed: number
  /** 例句语速倍数。 */
  sentenceSpeed: number
  /** 是否自动发音和预取单词。 */
  autoWord: boolean
  /** 是否自动朗读例句。 */
  autoSentence: boolean
  /** 当前已保存服务是否有密钥引用。 */
  hasKey: boolean
}

/** 每次只执行一个表单操作。 */
type Task = 'load' | 'save' | 'voices' | 'test' | 'preview'

/** 无需请求即可选择的美音和英音。 */
const presets = new Map([
  ['en-US-AvaNeural', '美音 · Ava'],
  ['en-GB-SoniaNeural', '英音 · Sonia'],
])

/** 保存前的表单副本，首次打开由后端设置覆盖。 */
const form = ref<Preferences>({
  enabled: false,
  baseUrl: '',
  voice: 'en-US-AvaNeural',
  wordSpeed: 0.9,
  sentenceSpeed: 1,
  autoWord: false,
  autoSentence: false,
  hasKey: false,
})

/** 当前输入的新密钥，保存或离开页面时清空。 */
const key = ref('')

/** 是否在下一次保存时移除密钥。 */
const clearKey = ref(false)

/** 当前地址返回的英语音色列表。 */
const loadedVoices = ref<string[]>([])

/** 读取成功后才允许编辑，避免用默认值覆盖已有设置。 */
const loaded = ref(false)

/** 当前正在请求的操作。 */
const task = ref<Task | null>(null)

/** 用于忽略停止试听或离开页面后的旧反馈。 */
let operationId = 0

/** 向用户报告已完成的操作。 */
const status = ref('')

/** 显示可操作的中文错误。 */
const error = ref('')

/** 合并两种预设、当前保存的音色与服务返回的选项。 */
const voiceOptions = computed(() => {
  const choices = new Map(presets)
  for (const id of [form.value.voice, ...loadedVoices.value]) {
    if (!choices.has(id)) choices.set(id, id)
  }
  return choices
})

/** 构建后端表单，已保存的密钥状态仅用于本地展示。 */
function draft() {
  const { hasKey: _hasKey, ...preferences } = form.value
  return { ...preferences, key: key.value || null, clearKey: clearKey.value }
}

/** 执行表单操作并展示当前操作的可见反馈。 */
async function run(name: Task, operation: () => Promise<string>): Promise<void> {
  if (task.value) return
  const id = ++operationId
  task.value = name
  status.value = ''
  error.value = ''
  try {
    const message = await operation()
    if (id === operationId) status.value = message
  } catch (reason) {
    if (id === operationId) error.value = speechError(reason).message
  } finally {
    if (id === operationId) task.value = null
  }
}

/** 读取已保存的设置。 */
function load(): void {
  void run('load', async () => {
    form.value = await invoke<Preferences>('get_speech')
    loaded.value = true
    return ''
  })
}

/** 保存表单并清空输入中的密钥。 */
function save(): void {
  void run('save', async () => {
    form.value = await invoke<Preferences>('save_speech', { draft: draft() })
    key.value = ''
    clearKey.value = false
    speechSettingsChanged()
    return '语音设置已保存。'
  })
}

/** 读取当前表单所指服务提供的英语音色。 */
function loadVoices(): void {
  void run('voices', async () => {
    loadedVoices.value = await invoke<string[]>('list_voices', { draft: draft() })
    return loadedVoices.value.length ? '英语音色列表已更新。' : '服务未返回英语音色。'
  })
}

/** 用当前表单合成固定例句，试听时将音频交给播放器。 */
function test(preview: boolean): void {
  void run(preview ? 'preview' : 'test', async () => {
    /** 发起测试和试听共用的合成请求。 */
    const request = () => invoke<ArrayBuffer>('test_speech', { draft: draft() })
    if (preview) {
      await previewSpeech(request)
      return '试听完成。'
    }
    await request()
    return '连接成功，服务已返回 MP3。'
  })
}

/** 停止设置页发起的试听，并允许继续编辑表单。 */
function stopPreview(): void {
  if (task.value !== 'preview') return
  operationId += 1
  task.value = null
  stopSpeech()
}

/** 勾选移除时清空尚未保存的新密钥。 */
function changeKeyRemoval(): void {
  if (clearKey.value) key.value = ''
}

onMounted(load)
onBeforeUnmount(() => {
  stopPreview()
  operationId += 1
  key.value = ''
})
</script>

<template>
  <form class="speech-settings" @submit.prevent="save">
    <fieldset :disabled="!loaded || task !== null">
      <label class="check master">
        <input v-model="form.enabled" type="checkbox" />
        <span>启用 Edge TTS</span>
      </label>

      <label class="field">
        <span>服务地址</span>
        <input
          v-model="form.baseUrl"
          type="text"
          inputmode="url"
          placeholder="http://localhost:5050/v1"
          spellcheck="false"
          @input="loadedVoices = []"
        />
      </label>
      <label class="field">
        <span>API 密钥（可选）</span>
        <input
          v-model="key"
          type="password"
          autocomplete="new-password"
          maxlength="1024"
          :disabled="clearKey"
          :placeholder="form.hasKey ? '仅已保存的服务地址可沿用密钥' : '输入服务使用的 Bearer 密钥'"
        />
      </label>
      <label v-if="form.hasKey" class="check">
        <input v-model="clearKey" type="checkbox" @change="changeKeyRemoval" />
        <span>移除已保存的密钥</span>
      </label>

      <div class="voice-row">
        <label class="field">
          <span>音色</span>
          <select v-model="form.voice">
            <option v-for="[id, name] in voiceOptions" :key="id" :value="id">{{ name }}</option>
          </select>
        </label>
        <button type="button" @click="loadVoices">
          <AudioLines :size="16" aria-hidden="true" /> 获取音色
        </button>
      </div>

      <div class="options">
        <div>
          <label class="field rate">
            <span>单词语速 <output>{{ form.wordSpeed }}×</output></span>
            <input v-model.number="form.wordSpeed" type="range" min="0.5" max="2" step="0.05" />
          </label>
          <label class="check">
            <input v-model="form.autoWord" type="checkbox" />
            <span>自动播放单词</span>
          </label>
        </div>
        <div>
          <label class="field rate">
            <span>例句语速 <output>{{ form.sentenceSpeed }}×</output></span>
            <input v-model.number="form.sentenceSpeed" type="range" min="0.5" max="2" step="0.05" />
          </label>
          <label class="check">
            <input v-model="form.autoSentence" type="checkbox" />
            <span>自动播放例句</span>
          </label>
        </div>
      </div>

      <div class="actions">
        <button type="submit" class="primary"><Save :size="16" aria-hidden="true" /> 保存设置</button>
        <button type="button" @click="test(false)"><Radio :size="16" aria-hidden="true" /> 测试连接</button>
        <button type="button" @click="test(true)"><Volume2 :size="16" aria-hidden="true" /> 试听例句</button>
      </div>
    </fieldset>

    <div v-if="task === 'preview'" class="actions">
      <button type="button" @click="stopPreview"><Square :size="15" aria-hidden="true" /> 停止试听</button>
    </div>
    <p v-if="error" class="feedback error" role="alert">{{ error }}</p>
    <p v-else-if="task || status" class="feedback" role="status">{{ task ? '正在处理语音请求…' : status }}</p>
    <button v-if="!loaded && !task" type="button" @click="load">重新读取设置</button>
  </form>
</template>

<style scoped>
.speech-settings {
  max-width: 43rem;
  color: var(--ink);
}

fieldset {
  display: grid;
  gap: 1rem;
  min-inline-size: 0;
  margin: 0;
  padding: 0;
  border: 0;
}

.field {
  display: grid;
  min-width: 0;
  gap: 0.375rem;
  font-weight: 600;
}

.field input:not([type='range']),
.field select,
button {
  box-sizing: border-box;
  min-height: 2.5rem;
  border: 1px solid var(--line);
  border-radius: 0.5rem;
  background: var(--paper);
  color: var(--ink);
  font: inherit;
}

.field input:not([type='range']), .field select {
  width: 100%;
  padding: 0.45rem 0.65rem;
}

input::placeholder { color: var(--muted); }
input[type='checkbox'], input[type='range'] { accent-color: var(--accent); }

.check {
  display: flex;
  align-items: center;
  width: fit-content;
  gap: 0.45rem;
}

.master { font-weight: 650; }

.voice-row, .options, .actions {
  display: flex;
  flex-wrap: wrap;
  gap: 0.65rem;
}

.voice-row { align-items: end; }
.voice-row .field { flex: 1 1 13rem; }

.options > div {
  box-sizing: border-box;
  flex: 1 1 13rem;
  padding: 0.75rem;
  border: 1px solid var(--line);
  border-radius: 0.5rem;
  background: var(--soft);
}

.rate { margin-bottom: 0.65rem; }
.rate > span { display: flex; justify-content: space-between; gap: 0.5rem; }
.rate output { color: var(--muted); font-variant-numeric: tabular-nums; }

button {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  gap: 0.35rem;
  padding: 0.35rem 0.7rem;
  cursor: pointer;
}

button:hover:not(:disabled) { background: var(--soft); }
button:disabled { opacity: 0.55; cursor: default; }
button.primary { border-color: var(--accent); background: var(--accent); color: var(--on-accent); }
button.primary:hover:not(:disabled) { background: var(--accent); filter: brightness(0.9); }

.speech-settings > .actions, .feedback { margin: 0.65rem 0 0; }
.feedback { color: var(--muted); }
.feedback.error { color: var(--error); font-weight: 600; }
</style>
