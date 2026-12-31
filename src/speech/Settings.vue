<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref } from 'vue'
import { AudioLines, Radio, Save, Square, Volume2 } from 'lucide-vue-next'
import { invoke } from '@tauri-apps/api/core'
import {
  audioType, engineOf, packError, previewSpeech, speechError, speechSettingsChanged, stopSpeech,
  type Engine, type Preferences, type Utterance,
} from './index'

/** 每次只执行一个表单操作。 */
type Task = 'load' | 'save' | 'voices' | 'test' | 'preview'

/** 保存前的可编辑值，未知的已保存模式需要重新选择。 */
interface Form extends Preferences {
  /** 可选引擎或待重新选择的空值。 */
  engine: Engine | ''
  /** 首版的本地声线，独立于高级在线音色。 */
  localVoice: string
  /** 是否在本地模式准备当前及下一题的语音。 */
  localPreload: boolean
}

/** 无需请求即可选择的美音和英音。 */
const presets = new Map([
  ['en-US-AvaNeural', '美音 · Ava'],
  ['en-GB-SoniaNeural', '英音 · Sonia'],
])

/** 保存前的表单副本，首次打开由后端设置覆盖。 */
const form = ref<Form>({
  baseUrl: '',
  voice: 'en-US-AvaNeural',
  wordSpeed: 0.9,
  sentenceSpeed: 1,
  autoWord: false,
  autoSentence: false,
  hasKey: false,
  engine: '',
  localVoice: 'eleanor',
  localPreload: true,
})

/** 与表单使用相同默认值的已保存快照，用于恢复在线字段、限制联网及提交版本。 */
const stored = ref<Form>()

/** 当前输入的新密钥，保存或离开页面时清空。 */
const key = ref('')

/** 是否在下一次保存时移除密钥。 */
const clearKey = ref(false)

/** 当前地址返回的英语音色列表。 */
const loadedVoices = ref<string[]>([])

/** 读取成功后才允许编辑，避免用默认值覆盖已有设置。 */
const loaded = ref(false)

/** 正在确认是否放弃未保存的在线字段。 */
const discardOnline = ref(false)

/** 当前正在请求的操作。 */
const task = ref<Task | null>(null)

/** 用于忽略停止试听或离开页面后的旧反馈。 */
let operationId = 0

/** 向用户报告已完成的操作。 */
const status = ref('')

/** 显示可操作的中文错误。 */
const error = ref('')

/** 不支持本地或仍使用旧接口时隐藏离线模式入口。 */
const supportsLocal = computed(() => Boolean(form.value.localPack && form.value.localPack.status !== 'unsupported'))

/** 已保存在线模式可试用草稿并查询音色。 */
const canUseOnline = computed(() => form.value.engine === 'online' && stored.value && engineOf(stored.value) === 'online')

/** 地址、音色或密钥编辑需保存后才能替代保留的在线配置。 */
const onlineProfileEdited = computed(() => Boolean(stored.value && (
  form.value.baseUrl !== stored.value.baseUrl || form.value.voice !== stored.value.voice || key.value || clearKey.value
)))

/** 对比可保存字段，试听、音色查询及旧版省略的默认值不会触发离页确认。 */
const hasUnsavedChanges = computed(() => {
  // 已提交的保存无法撤回。若保存失败，操作结束后会重新保护仍在表单中的草稿。
  if (task.value === 'save') return false
  const original = stored.value
  const current = form.value
  return Boolean(original && (onlineProfileEdited.value || current.engine !== original.engine ||
    current.wordSpeed !== original.wordSpeed || current.sentenceSpeed !== original.sentenceSpeed ||
    current.autoWord !== original.autoWord || current.autoSentence !== original.autoSentence ||
    current.localVoice !== original.localVoice || current.localPreload !== original.localPreload))
})
defineExpose({ hasUnsavedChanges })

/** 离线模式仅允许通过显式操作试用当前版本保留的在线配置。 */
const canTrySavedOnline = computed(() => form.value.engine === 'online' && stored.value?.engine === 'local' &&
  stored.value.revision !== undefined && Boolean(stored.value.baseUrl) && !onlineProfileEdited.value)

/** 本地试听要求组件可用，已启用后丢包仍可保留本地设置。 */
const packReady = computed(() => form.value.localPack?.status === 'ready')

/** 只有首次启用本地需要前置安装，保存时后端仍会验证。 */
const canSave = computed(() => Boolean(form.value.engine && (form.value.engine === 'online' ||
  packReady.value || stored.value?.engine === 'local')))

/** 展示当前架构的合成资源大小，系统安装空间还包括许可和平台打包开销。 */
const packSize = computed(() => {
  const bytes = form.value.localPack?.bytes
  return bytes == null ? '未知' : `${(bytes / 1024 ** 2).toFixed(2)} MiB（${bytes.toLocaleString('zh-CN')} 字节）`
})

/** 保留本地模式下的已存音色，方便更改草稿后重新选回。 */
const voiceOptions = computed(() => {
  const choices = new Map(presets)
  const original = stored.value
  if (original?.engine === 'local' && !choices.has(original.voice)) choices.set(original.voice, original.voice)
  for (const id of [form.value.voice, ...loadedVoices.value]) {
    if (!choices.has(id)) choices.set(id, id)
  }
  return choices
})

/** 在 UI 中展开旧接口的默认行为，同时保留来源快照供还原。 */
function apply(next: Preferences): void {
  stored.value = {
    ...next, engine: engineOf(next) ?? '', localVoice: next.localVoice ?? 'eleanor',
    localPreload: next.localPreload ?? true,
  }
  form.value = { ...stored.value }
  key.value = ''
  clearKey.value = false
}

/** 只提交可写字段，离线提交始终不携带密钥编辑。 */
function draft() {
  const { baseUrl, voice, wordSpeed, sentenceSpeed, autoWord, autoSentence, engine, localVoice, localPreload } = form.value
  return {
    baseUrl, voice, wordSpeed, sentenceSpeed, autoWord, autoSentence, engine, localVoice, localPreload,
    expectedRevision: stored.value?.revision,
    key: engine === 'online' ? key.value || null : null,
    clearKey: engine === 'online' && clearKey.value,
  }
}

/** 执行表单操作，只有当前操作可更新界面反馈。 */
async function run(name: Task, operation: (id: number) => Promise<string>): Promise<void> {
  if (task.value) return
  const id = ++operationId
  task.value = name
  status.value = ''
  error.value = ''
  try {
    const message = await operation(id)
    if (id === operationId) status.value = message
  } catch (reason) {
    if (id === operationId) error.value = speechError(reason).message
  } finally {
    if (id === operationId) task.value = null
  }
}

/** 读取已保存的设置，失败时禁用编辑以免覆盖旧偏好。 */
function load(): void {
  if (task.value) return
  loaded.value = false
  void run('load', async id => {
    const next = await invoke<Preferences>('get_speech')
    if (id === operationId) {
      apply(next)
      speechSettingsChanged(next, false)
      loadedVoices.value = []
      loaded.value = true
    }
    return ''
  })
}

/** 模式选择先保护有编辑的在线草稿，返回时保留全部输入。 */
function chooseEngine(event: Event): void {
  const select = event.target as HTMLSelectElement
  const engine = select.value
  if (engine !== 'online' && engine !== 'local') return
  if (engine === 'local' && onlineProfileEdited.value) {
    select.value = form.value.engine
    discardOnline.value = true
    return
  }
  form.value.engine = engine
  error.value = ''
  status.value = ''
}

/** 还原在线字段，保留语速和自动播放等共享草稿。 */
function confirmDiscard(): void {
  const original = stored.value
  if (!original) return
  form.value.baseUrl = original.baseUrl
  form.value.voice = original.voice
  form.value.engine = 'local'
  key.value = ''
  clearKey.value = false
  loadedVoices.value = []
  discardOnline.value = false
  error.value = ''
  status.value = ''
}

/** 持久化成功才发布新的调度设置，失败时保留草稿和原设置。 */
function save(): void {
  if (!loaded.value || !canSave.value || discardOnline.value) return
  void run('save', async id => {
    const changes = draft()
    const next = await invoke<Preferences>('save_speech', { draft: changes })
    // 页面已离开时，已提交的保存仍需同步给学习页。
    speechSettingsChanged(next, Boolean(changes.key) || changes.clearKey)
    if (id === operationId) apply(next)
    return '语音设置已保存。'
  })
}

/** 从已允许联网的草稿获取英语音色，响应不能更新已卸载的表单。 */
function loadVoices(): void {
  if (!canUseOnline.value) return
  void run('voices', async id => {
    const voices = await invoke<string[]>('list_voices', { draft: draft() })
    if (id === operationId) loadedVoices.value = voices
    return voices.length ? '英语音色列表已更新。' : '服务未返回英语音色。'
  })
}

/** 用对应语速合成固定短语，试听与测试都验证返回格式。 */
function test(preview: boolean, kind: Utterance['kind'] = 'sentence'): void {
  const engine = form.value.engine
  const useSavedOnline = kind === 'sentence' && canTrySavedOnline.value
  if (!engine || (engine === 'online' ? !canUseOnline.value && !useSavedOnline : !packReady.value || !preview)) return
  void run(preview ? 'preview' : 'test', async () => {
    /** 试听与测试使用相同的草稿，后端按指定类别选择固定文本。 */
    const request = () => invoke<ArrayBuffer>('test_speech', {
      draft: draft(), kind, ...(useSavedOnline ? { useSavedOnline: true } : {}),
    })
    if (preview) return await previewSpeech(request, engine) ? '试听完成。' : ''
    audioType(await request(), engine)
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
    <fieldset :disabled="!loaded || task !== null || discardOnline">
      <label class="field">
        <span>发音模式</span>
        <select :value="form.engine" @change="chooseEngine">
          <option value="" disabled>请选择模式</option>
          <option v-if="supportsLocal || form.engine === 'local'" value="local" :disabled="!supportsLocal">本地离线语音</option>
          <option value="online">高级在线语音</option>
        </select>
      </label>

      <template v-if="form.engine === 'local'">
        <div class="pack-info">
          <dl aria-label="本地语音组件">
            <dt>模型</dt><dd>Kitten Pico INT4</dd>
            <dt>音色</dt><dd>Eleanor</dd>
            <dt>语音包版本</dt><dd>{{ form.localPack?.version ?? '未知' }}</dd>
            <dt>语音资源</dt><dd>{{ packSize }}</dd>
            <dt>组件状态</dt><dd>{{ packReady ? '可用' : packError(form.localPack?.status) }}</dd>
          </dl>
          <label class="check">
            <input v-model="form.localPreload" type="checkbox" />
            <span>预取当前题和下一题的单词及首条英文例句</span>
          </label>
        </div>
      </template>

      <template v-else-if="form.engine === 'online'">
        <p v-if="loaded && !canUseOnline" class="feedback" role="status">
          {{ canTrySavedOnline ? '可测试和试听已保存的在线配置。保存前，学习页仍使用本地语音。' : '保存后可使用在线服务。' }}
        </p>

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
          <span>API 密钥（{{ form.hasKey ? '已保存' : '未保存，可选' }}）</span>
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
          <button type="button" :disabled="!canUseOnline" @click="loadVoices">
            <AudioLines :size="16" aria-hidden="true" /> 获取音色
          </button>
        </div>
      </template>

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

      <p v-if="form.engine === 'online'" class="feedback">配置服务后，学习页会联网准备当前及后四题的单词和首条英文例句。关闭自动播放仍会准备，隐藏窗口时暂停。音频缓存最多 128 条、共 2 MiB。</p>
      <div class="actions">
        <button type="submit" class="primary" :disabled="!canSave"><Save :size="16" aria-hidden="true" /> 保存设置</button>
        <template v-if="form.engine === 'local'">
          <button type="button" :disabled="!packReady" @click="test(true, 'word')"><Volume2 :size="16" aria-hidden="true" /> 试听单词</button>
          <button type="button" :disabled="!packReady" @click="test(true)"><Volume2 :size="16" aria-hidden="true" /> 试听例句</button>
        </template>
        <template v-else-if="form.engine === 'online'">
          <button type="button" :disabled="!canUseOnline && !canTrySavedOnline" @click="test(false)"><Radio :size="16" aria-hidden="true" /> 测试连接</button>
          <button type="button" :disabled="!canUseOnline && !canTrySavedOnline" @click="test(true)"><Volume2 :size="16" aria-hidden="true" /> 试听例句</button>
        </template>
      </div>
    </fieldset>

    <div v-if="discardOnline" class="discard">
      <p role="status">切换到本地语音会放弃未保存的在线地址、音色和密钥编辑。</p>
      <div class="actions">
        <button type="button" @click="discardOnline = false">返回编辑</button>
        <button type="button" @click="confirmDiscard">放弃在线编辑</button>
      </div>
    </div>
    <div v-if="task === 'preview'" class="actions">
      <button type="button" @click="stopPreview"><Square :size="15" aria-hidden="true" /> 停止试听</button>
    </div>
    <p v-if="error" class="feedback error" role="alert">{{ error }}</p>
    <p v-else-if="task || status" class="feedback" role="status">{{ task ? '正在处理语音请求…' : status }}</p>
    <div v-if="!task && !discardOnline && (!loaded || error || (form.engine === 'local' && !packReady))" class="actions">
      <button type="button" @click="load">重新读取设置</button>
    </div>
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

button:hover:not(.primary, :disabled) { background: var(--soft); }
button.primary { border-color: var(--accent); background: var(--accent); color: var(--on-accent); }

.speech-settings > .actions, .feedback { margin: 0.65rem 0 0; }
.feedback { color: var(--muted); }
.feedback.error { color: var(--error); font-weight: 600; }
.pack-info, .discard {
  display: grid;
  min-width: 0;
  gap: 0.6rem;
  padding: 0.75rem;
  border: 1px solid var(--line);
  border-radius: 0.5rem;
  background: var(--soft);
}
.pack-info dl {
  display: grid;
  grid-template-columns: max-content minmax(0, 1fr);
  gap: 0.375rem 0.75rem;
  margin: 0;
}
.pack-info dt { font-weight: 600; }
.pack-info dd, .discard p { margin: 0; overflow-wrap: anywhere; }
.feedback { overflow-wrap: anywhere; }
button:focus-visible, input:focus-visible, select:focus-visible {
  outline: 2px solid var(--accent);
  outline-offset: 2px;
}
</style>
