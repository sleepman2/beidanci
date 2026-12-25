<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import {
  ArrowLeft, ArrowRight, BookOpen, Check, ChevronLeft, ChevronRight,
  Eye, Lightbulb, LoaderCircle, RotateCcw, Star, Volume2, X,
} from 'lucide-vue-next'
import type { Grade, Session, Stage, TaskData } from '../model'
import { preload, speak, speechError, stopSpeech, waitingKind, type Utterance } from '../speech'

/** 当前题加后四题，按队列位置限制预取范围。 */
const PRELOAD_POSITIONS = 5

const props = defineProps<{
  /** 提供当前任务的单词及详情。 */
  data: TaskData
  /** 接收父组件持有的学习快照。 */
  session: Session
  /** 父组件保存时锁住会修改会话的操作。 */
  busy: boolean
  /** 浮窗模式收紧留白及工具栏。 */
  compact: boolean
  /** 由父组件判断本轮是否有可撤销的操作。 */
  canUndo: boolean
  /** 已无下一组可学时，完成页提供返回首页的入口。 */
  hasNext: boolean
}>()

const emit = defineEmits<{
  /** 由父组件结算当前题。 */
  answer: [grade: Grade]
  /** 请求父组件保存当前题的展示状态。 */
  update: [session: Session]
  /** 请求标记当前单词为熟词。 */
  mark: []
  /** 请求恢复上一次可撤销的操作。 */
  undo: []
  /** 返回任务页面，带上尚未提交给父组件的拼写草稿。 */
  exit: [draft?: string]
  /** 请求开始下一组。 */
  next: []
}>()

/** 题型对应的操作提示。 */
const stageLabels: Record<Stage, string> = {
  // 看单词并选择中文释义。
  choice: '选择释义',
  // 看英文回忆中文释义。
  recall: '看词想义',
  // 看中文回忆英文单词。
  reverse: '看义想词',
  // 输入英文拼写再检查。
  spell: '拼写练习',
  // 复习时先回忆中文释义。
  review: '复习单词',
}

/** 揭晓后可提交的自评档位，顺序与数字键对应。 */
const grades: Array<{
  /** 传给父组件的记忆评分。 */
  value: Grade
  /** 显示在自评按钮上的标签。 */
  label: string
}> = [
  { value: 1, label: '忘了' },
  { value: 2, label: '困难' },
  { value: 3, label: '记得' },
  { value: 4, label: '简单' },
]

/** 词表按契约中的唯一单词键索引，供题目和候选项共用。 */
const wordsByKey = computed(() => new Map(props.data.words.map(word => [word.key, word])))
/** 首项是父组件安排的当前题。 */
const item = computed(() => props.session.queue[0])
/** 当前题引用的词条。 */
const word = computed(() => item.value && wordsByKey.value.get(item.value.key))
/** 同一个词进入新题型或回练时，重置局部展示状态。 */
const questionId = computed(() =>
  JSON.stringify([props.data.task.id, props.session.mode, item.value?.key, item.value?.stage, item.value?.attempts]),
)
/** 反向和拼写题需要先藏起英文和发音。 */
const hidesEnglish = computed(() => item.value?.stage === 'reverse' || item.value?.stage === 'spell')
/** 仅在英文已展示时可以播放发音。 */
const showsEnglish = computed(() => !hidesEnglish.value || props.session.revealed)
/** 在回想中文释义时允许用英文例句作提示。 */
const canHint = computed(() => item.value?.stage === 'recall' || item.value?.stage === 'review')
/** 按父组件给出的顺序显示候选释义。 */
const options = computed(() => props.session.options.flatMap(key => {
  /** 词表中与此选项匹配的词条。 */
  const option = wordsByKey.value.get(key)
  return option ? [option] : []
}))
/** 选择题结算取决于选中的单词键，空串表示不认识。 */
const choiceCorrect = computed(() => props.session.chosen === word.value?.key)
/** 拼写按词键的首尾空白和大小写规则核对。 */
const spellingCorrect = computed(() => props.session.draft.trim().toLowerCase() === word.value?.key)
/** 检查拼写或退出学习时写回草稿，避免逐键触发持久化。 */
const spelling = ref(props.session.draft)
/** 拼写输入用于切题时聚焦。 */
const spellingInput = ref<HTMLInputElement>()
/** 学习区是浮窗内的独立滚动容器。 */
const panel = ref<HTMLElement>()
/** 用户当前查看的例句位置。 */
const sentenceIndex = ref(0)
/** 用户可独立切换当前例句的中文译文。 */
const showTranslation = ref(true)
/** 当前例句，允许原词条没有例句。 */
const sentence = computed(() => word.value?.sentences[sentenceIndex.value])
/** 手动播放失败时就地显示具体原因，切题或重新播放时清空。 */
const audioError = ref('')
/** 例句翻页或揭晓时，自动朗读需等待当前单词播完。 */
let wordPlayback: Promise<boolean> | null = null
/** 完成和标熟都会从后续练习中移除单词，合计为已处理数。 */
const processed = computed(() => props.session.finished + props.session.marked)
/** 进度按单词结算，仍在回练中的单词保持未完成。 */
const progress = computed(() => props.session.total > 0
  ? processed.value / props.session.total * 100
  : 0)

/** 保存选择题作答并揭晓，继续时才做结算。 */
function selectOption(key: string) {
  if (props.busy || props.session.revealed) return
  emit('update', { ...props.session, chosen: key, revealed: true })
}

/** 揭晓回忆题答案，等待用户自评。 */
function reveal() {
  if (props.busy || props.session.revealed) return
  emit('update', { ...props.session, revealed: true })
}

/** 主动放弃时提交空串，和拼错一样安排回练。 */
function checkSpelling(skip = false) {
  if (props.busy || props.session.revealed || (!skip && !spelling.value.trim())) return
  emit('update', { ...props.session, draft: skip ? '' : spelling.value, revealed: true })
}

/** 提交已揭晓题目的评分。 */
function submitGrade(grade: Grade) {
  if (props.busy || !props.session.revealed) return
  stopSpeech()
  emit('answer', grade)
}

/** 选择题及拼写题按对错继续。 */
function continueQuestion() {
  /** 当前客观题的核对结果。 */
  const correct = item.value?.stage === 'choice' ? choiceCorrect.value : spellingCorrect.value
  submitGrade(correct ? 3 : 1)
}

/** 未揭晓时只显示英文例句提示，不展示译文。 */
function showHint() {
  if (props.busy || props.session.hint || !canHint.value || !sentence.value?.en) return
  emit('update', { ...props.session, hint: true })
}

/** 按可用的分页按钮切换当前例句，只停止旧例句，不影响正在播放的单词。 */
function moveSentence(offset: number) {
  stopSpeech('sentence')
  audioError.value = ''
  sentenceIndex.value += offset
}

/** 只为已展示的英文发音，取消时返回 false 以终止自动连播。 */
async function play(kind: Utterance['kind'], automatic = false): Promise<boolean> {
  if (!showsEnglish.value) return false
  if (kind === 'sentence' && !props.session.revealed && !props.session.hint) return false
  const text = kind === 'word' ? word.value?.word : sentence.value?.en
  if (!text?.trim()) return false
  audioError.value = ''
  const task = speak(text, kind, automatic)
  if (kind === 'word') wordPlayback = task
  try {
    return await task
  } catch (reason) {
    if (!automatic) audioError.value = speechError(reason).message
    return false
  } finally {
    if (wordPlayback === task) wordPlayback = null
  }
}

/** 标熟和撤销均需先停止旧题发音，避免保存期间仍播出旧结果。 */
function changeQuestion(action: 'mark' | 'undo') {
  stopSpeech()
  audioError.value = ''
  if (action === 'mark') emit('mark')
  else emit('undo')
}

/** 离开时取消发音意图、停止语音，并让父组件保存尚未提交的拼写。 */
function exit() {
  if (props.busy) return
  stopSpeech()
  if (item.value?.stage === 'spell' && !props.session.revealed && spelling.value !== props.session.draft) {
    emit('exit', spelling.value)
  } else {
    emit('exit')
  }
}

/** 处理学习快捷键，保留输入框、按钮和系统组合键的原生行为。 */
function handleKey(event: KeyboardEvent) {
  if (event.defaultPrevented || event.isComposing || event.repeat ||
      event.altKey || event.ctrlKey || event.metaKey || event.shiftKey || props.busy) return

  /** 快捷键忽略字母大小写。 */
  const key = event.key.toLowerCase()
  if (key === 'escape') {
    event.preventDefault()
    exit()
    return
  }

  /** 避免拼写输入、输入法和控件操作触发页面答题。 */
  const target = event.target instanceof HTMLElement ? event.target : null
  if (target?.closest('input, textarea, select, [contenteditable]')) return

  if (key === ' ' && target?.closest('button, a, [role="button"]')) return
  if (!word.value) {
    if (key === ' ' && !item.value) {
      event.preventDefault()
      emit('next')
    }
    return
  }

  /** 为判断数字键和空格行为，读取当前题型。 */
  const stage = item.value?.stage
  if (key === ' ') {
    event.preventDefault()
    if (stage === 'choice' || stage === 'spell') {
      if (props.session.revealed) continueQuestion()
      else if (stage === 'spell') spellingInput.value?.focus()
    } else if (!props.session.revealed) {
      reveal()
    }
    return
  }

  if (/^[1-4]$/.test(key)) {
    /** 数字 1 至 4 对应候选项或自评档位。 */
    const grade = Number(key) as Grade
    event.preventDefault()
    if (stage === 'choice') {
      /** 数字键指向的候选可能不存在。 */
      const option = options.value[grade - 1]
      if (option) selectOption(option.key)
    } else if (stage !== 'spell') {
      submitGrade(grade)
    }
    return
  }

  if (key === 'm') {
    event.preventDefault()
    changeQuestion('mark')
  } else if (key === 'p' && showsEnglish.value) {
    event.preventDefault()
    void play('word')
  } else if (key === 'e' && sentence.value?.en && (canHint.value || props.session.revealed)) {
    event.preventDefault()
    if (!props.session.revealed && !props.session.hint) showHint()
    else void play('sentence')
  }
}

/** 同一个词进入新题型或回练时，同步取消播放并重置局部展示状态。 */
watch(questionId, () => {
  stopSpeech()
  spelling.value = props.session.draft
  sentenceIndex.value = 0
  showTranslation.value = true
  audioError.value = ''
}, { flush: 'sync' })

watch(questionId, () => {
  if (panel.value) panel.value.scrollTop = 0
  spellingInput.value?.focus({ preventScroll: true })
}, { flush: 'post' })

/** 提示、答案和例句翻页共用同一处自动发音逻辑。 */
const visibleSentence = computed(() => {
  if (!props.session.revealed && !props.session.hint) return undefined
  const text = sentence.value?.en.trim()
  return text || undefined
})

watch([questionId, showsEnglish, visibleSentence], async ([id, visible, example], previous, onCleanup) => {
  // 单词播放中翻页时，仅最新的例句可以接着播。
  let stale = false
  onCleanup(() => { stale = true })
  if (!visible) {
    stopSpeech()
    return
  }
  if (id !== previous[0] || visible !== previous[1]) {
    if (!await play('word', true)) return
  } else {
    stopSpeech('sentence')
    if (wordPlayback && !await wordPlayback.catch(() => false)) return
  }
  if (!stale && example) await play('sentence', true)
}, { immediate: true })

/** 只准备各题的单词和首条有效英文例句，其他例句在实际朗读时请求。 */
watch(() => props.session.queue.slice(0, PRELOAD_POSITIONS).map(item => wordsByKey.value.get(item.key)), entries => {
  const items: Utterance[] = []
  for (const entry of entries) {
    if (!entry) continue
    items.push({ text: entry.word, kind: 'word' })
    const first = entry.sentences.find(sentence => sentence.en.trim())
    if (first) items.push({ text: first.en, kind: 'sentence' })
  }
  preload(items)
}, { immediate: true })

onMounted(() => {
  window.addEventListener('keydown', handleKey)
  spellingInput.value?.focus({ preventScroll: true })
})

onBeforeUnmount(() => {
  window.removeEventListener('keydown', handleKey)
  // 卸载时取消所有播放意图并清空预加载需求，旧请求完成后不会再触发界面或续播。
  stopSpeech()
  preload([])
})
</script>

<template>
  <section ref="panel" class="study" :class="{ compact }" aria-label="单词学习" :aria-busy="busy">
    <header class="toolbar">
      <button class="tool" type="button" title="退出学习（Esc）" aria-label="退出学习" :disabled="busy" @click="exit">
        <ArrowLeft aria-hidden="true" />
        <span>退出</span>
      </button>
      <div class="progress">
        <div class="progress-label">
          <span>{{ session.mode === 'learn' ? '单词学习' : '单词复习' }}</span>
          <span>{{ processed }} / {{ session.total }}</span>
        </div>
        <div
          class="progress-track"
          role="progressbar"
          aria-label="本组进度"
          :aria-valuenow="processed"
          :aria-valuemax="session.total || 1"
        >
          <div :style="{ inlineSize: `${progress}%` }"></div>
        </div>
      </div>
      <div class="tools">
        <button v-if="word" class="tool" type="button" title="标为熟词（M）" aria-label="标为熟词" :disabled="busy" @click="changeQuestion('mark')">
          <Star aria-hidden="true" />
          <span>标熟</span>
        </button>
        <button class="tool icon" type="button" title="撤销上次操作" aria-label="撤销上次操作" :disabled="busy || !canUndo" @click="changeQuestion('undo')">
          <RotateCcw aria-hidden="true" />
        </button>
      </div>
    </header>

    <div v-if="item && word" class="question">
      <div class="prompt">
        <p class="stage">{{ stageLabels[item.stage] }}</p>
        <div v-if="showsEnglish" class="word-row">
          <h1 lang="en">{{ word.word }}</h1>
          <button class="tool icon word-audio" type="button" title="播放单词（P）" aria-label="播放单词" @click="play('word')">
            <LoaderCircle v-if="waitingKind === 'word'" class="spin" aria-hidden="true" />
            <Volume2 v-else aria-hidden="true" />
          </button>
        </div>
        <p v-if="showsEnglish && (word.phonetic || word.uk)" class="phonetic">
          /{{ word.phonetic || word.uk }}/
        </p>
        <p
          v-if="hidesEnglish || (session.revealed && item.stage !== 'choice')"
          class="meaning"
          :class="{ 'meaning-prompt': !showsEnglish }"
        >
          {{ word.meaning }}
        </p>
      </div>

      <div v-if="item.stage === 'choice'" class="choice">
        <div class="options" role="group" aria-label="候选释义">
          <button
            v-for="(option, index) in options"
            :key="option.key"
            class="option"
            :class="{
              correct: session.revealed && option.key === word.key,
              incorrect: session.revealed && option.key === session.chosen && !choiceCorrect,
            }"
            type="button"
            :disabled="busy || session.revealed"
            @click="selectOption(option.key)"
          >
            <kbd v-if="index < 4">{{ index + 1 }}</kbd>
            <span>{{ option.meaning }}</span>
            <Check v-if="session.revealed && option.key === word.key" aria-label="正确答案" />
            <X v-else-if="session.revealed && option.key === session.chosen" aria-label="选错" />
          </button>
        </div>
        <button v-if="!session.revealed" class="tool skip" type="button" :disabled="busy" @click="selectOption('')">
          不认识
        </button>
      </div>

      <form v-if="item.stage === 'spell' && !session.revealed" class="spell" @submit.prevent="checkSpelling()">
        <input
          ref="spellingInput"
          v-model="spelling"
          aria-label="输入英文拼写"
          placeholder="输入英文拼写"
          lang="en"
          autocomplete="off"
          autocapitalize="off"
          spellcheck="false"
          :readonly="busy"
        >
        <button class="primary" type="submit" :disabled="busy || !spelling.trim()">检查拼写</button>
        <button class="tool" type="button" :disabled="busy" @click="checkSpelling(true)">想不起来</button>
      </form>

      <div v-if="session.revealed && (item.stage === 'choice' || item.stage === 'spell')" class="result">
        <p
          v-if="item.stage === 'choice'"
          role="status"
          :class="{ error: !choiceCorrect }"
        >{{ choiceCorrect ? '选对了' : session.chosen === '' ? '记住这个释义' : '选错了' }}</p>
        <div v-else role="status">
          <p v-if="spellingCorrect">拼写正确</p>
          <p v-else-if="!session.draft">记住这个拼写，稍后再试</p>
          <p v-else class="error">拼写有误，你输入了 <b lang="en">{{ session.draft.trim() }}</b></p>
        </div>
        <button class="primary" type="button" :disabled="busy" @click="continueQuestion">
          继续 <ArrowRight aria-hidden="true" />
        </button>
      </div>

      <template v-else-if="item.stage !== 'choice' && item.stage !== 'spell'">
        <div v-if="session.revealed" class="grades" role="group" aria-label="记忆程度自评">
          <button
            v-for="grade in grades"
            :key="grade.value"
            class="grade"
            :class="{ primary: grade.value === 3 }"
            type="button"
            :disabled="busy"
            @click="submitGrade(grade.value)"
          >
            <kbd>{{ grade.value }}</kbd> {{ grade.label }}
          </button>
        </div>
        <template v-else>
          <div v-if="canHint && session.hint && sentence?.en" class="hint">
            <p lang="en">{{ sentence.en }}</p>
            <button class="tool icon" type="button" title="播放例句（E）" aria-label="播放例句" @click="play('sentence')">
              <LoaderCircle v-if="waitingKind === 'sentence'" class="spin" aria-hidden="true" />
              <Volume2 v-else aria-hidden="true" />
            </button>
          </div>
          <div class="actions">
            <button
              v-if="canHint && !session.hint && sentence?.en"
              class="tool hint-button"
              type="button"
              title="显示英文例句提示（E）"
              :disabled="busy"
              @click="showHint"
            ><Lightbulb aria-hidden="true" /> 例句提示</button>
            <button class="primary" type="button" title="显示答案（空格）" :disabled="busy" @click="reveal">
              <Eye aria-hidden="true" /> 显示答案
            </button>
          </div>
        </template>
      </template>

      <p v-if="audioError" class="error audio-error" role="alert">{{ audioError }}</p>

      <div v-if="session.revealed && (sentence || word.phrases.length || word.mnemonic || word.definition)" class="details">
        <section v-if="sentence" aria-label="例句">
          <div class="detail-heading">
            <h2>例句</h2>
            <div v-if="word.sentences.length > 1" class="pager">
              <button class="tool icon" type="button" aria-label="上一条例句" :disabled="sentenceIndex === 0" @click="moveSentence(-1)">
                <ChevronLeft aria-hidden="true" />
              </button>
              <span>{{ sentenceIndex + 1 }} / {{ word.sentences.length }}</span>
              <button class="tool icon" type="button" aria-label="下一条例句" :disabled="sentenceIndex + 1 === word.sentences.length" @click="moveSentence(1)">
                <ChevronRight aria-hidden="true" />
              </button>
            </div>
          </div>
          <div class="sentence">
            <p v-if="sentence.en" lang="en">{{ sentence.en }}</p>
            <button v-if="sentence.en" class="tool icon" type="button" title="播放例句（E）" aria-label="播放例句" @click="play('sentence')">
              <LoaderCircle v-if="waitingKind === 'sentence'" class="spin" aria-hidden="true" />
              <Volume2 v-else aria-hidden="true" />
            </button>
          </div>
          <div v-if="sentence.zh" class="translation">
            <p v-if="showTranslation">{{ sentence.zh }}</p>
            <button class="tool toggle" type="button" :aria-expanded="showTranslation" @click="showTranslation = !showTranslation">
              {{ showTranslation ? '隐藏译文' : '显示译文' }}
            </button>
          </div>
        </section>
        <section v-if="word.phrases.length" aria-label="短语">
          <h2>短语</h2>
          <ul class="phrases">
            <li v-for="(phrase, index) in word.phrases" :key="index">
              <span lang="en">{{ phrase.en }}</span> <span>{{ phrase.zh }}</span>
            </li>
          </ul>
        </section>
        <section v-if="word.mnemonic" aria-label="助记">
          <h2>助记</h2>
          <p>{{ word.mnemonic }}</p>
        </section>
        <section v-if="word.definition" aria-label="英文释义">
          <h2>英文释义</h2>
          <p lang="en">{{ word.definition }}</p>
        </section>
      </div>
    </div>

    <div v-else-if="!item" class="summary">
      <BookOpen class="summary-icon" aria-hidden="true" />
      <h1>本组完成</h1>
      <dl>
        <div><dt>完成</dt><dd>{{ session.finished }}</dd></div>
        <div><dt>出错</dt><dd>{{ session.mistakes.length }}</dd></div>
        <div><dt>标熟</dt><dd>{{ session.marked }}</dd></div>
      </dl>
      <button v-if="hasNext" class="primary" type="button" :disabled="busy" @click="emit('next')">
        再来一组 <ArrowRight aria-hidden="true" />
      </button>
      <button v-else class="primary" type="button" :disabled="busy" @click="exit">返回首页</button>
    </div>
    <div v-else class="summary">
      <p role="status">找不到当前单词。</p>
      <button class="primary" type="button" :disabled="busy" @click="exit">退出学习</button>
    </div>
  </section>
</template>

<style scoped>
.study {
  /* 错误反馈颜色与绿色正确状态保持区分。 */
  --study-error: var(--error);
  box-sizing: border-box;
  display: flex;
  flex-direction: column;
  height: 100%;
  min-height: 0;
  overflow: auto;
  scrollbar-gutter: stable;
  padding: clamp(14px, 3vw, 32px);
  background: var(--paper, #fbfaf5);
  color: var(--ink, #153d35);
  font-family: inherit;
  line-height: 1.5;
}

.study * { box-sizing: border-box; }
.study button, .study input { font: inherit; }
.study p, .study h1, .study h2, .study dl, .study dd { margin: 0; }
.study p, .option span, .phrases { overflow-wrap: anywhere; }
.study button { cursor: pointer; }
.study button:disabled { cursor: default; }
.study .option:disabled { opacity: 1; }
.study button:focus-visible, .study input:focus-visible {
  outline: 2px solid var(--accent, #17624d);
  outline-offset: 3px;
}

.toolbar {
  display: flex;
  align-items: center;
  gap: clamp(8px, 2vw, 20px);
  width: min(100%, 860px);
  margin-inline: auto;
  padding-bottom: 12px;
  border-bottom: 1px solid var(--line, #d5e2d9);
}

.tools { display: flex; gap: 2px; }
.progress { flex: 1; min-width: 0; }
.progress-label {
  display: flex;
  justify-content: space-between;
  gap: 6px;
  margin-bottom: 4px;
  color: var(--muted, #576f65);
  font-size: .75rem;
  font-variant-numeric: tabular-nums;
}

.progress-track {
  height: 4px;
  overflow: hidden;
  border-radius: 5px;
  background: var(--line, #d5e2d9);
}

.progress-track div { height: 100%; border-radius: inherit; background: var(--accent, #17624d); }

.tool, .primary, .grade {
  display: inline-flex;
  min-height: 36px;
  align-items: center;
  justify-content: center;
  gap: 6px;
  padding: 5px 9px;
  border: 1px solid transparent;
  border-radius: 8px;
  background: transparent;
  color: inherit;
  white-space: nowrap;
}

.tool svg, .primary svg, .option svg { width: 17px; height: 17px; flex: none; }
/* 等待语音返回期间旋转加载图标。 */
.spin { animation: study-spin 1s linear infinite; }
@keyframes study-spin {
  to { transform: rotate(360deg); }
}
.tool.icon { width: 36px; padding: 0; }
.tool:not(:disabled):hover, .grade:not(.primary, :disabled):hover, .option:not(:disabled):hover {
  background: var(--soft, #e7f2e9);
}
.tool:disabled, .grade:disabled, .primary:disabled { opacity: .48; }

.question, .summary {
  width: min(100%, 620px);
  margin-inline: auto;
  padding-block: clamp(16px, 5vh, 44px) 4px;
  text-align: center;
}

.prompt { margin-bottom: 16px; }
.prompt .stage {
  margin-bottom: 5px;
  color: var(--muted, #576f65);
  font-size: .82rem;
}
.word-row {
  display: flex;
  align-items: center;
  justify-content: center;
  gap: 8px;
}
.word-row h1 {
  min-width: 0;
  overflow-wrap: anywhere;
  font-size: clamp(2rem, 6.5vw, 3.75rem);
  font-weight: 700;
  line-height: 1.12;
}
.word-audio {
  flex: none;
  border-color: var(--line, #d5e2d9);
  color: var(--accent, #17624d);
}
.phonetic { color: var(--muted, #576f65); }
.prompt .meaning { margin-top: 6px; font-size: 1.06rem; white-space: pre-line; }
.meaning-prompt { font-size: clamp(1.18rem, 3.3vw, 1.8rem); font-weight: 650; }

.options {
  display: grid;
  grid-template-columns: repeat(2, minmax(0, 1fr));
  gap: 8px;
}
.option, .grade, .spell input, .hint {
  min-width: 0;
  border: 1px solid var(--line, #d5e2d9);
  border-radius: 8px;
  background: var(--paper, #fbfaf5);
  color: inherit;
}
.option {
  display: flex;
  min-height: 44px;
  align-items: center;
  gap: 8px;
  padding: 7px 9px;
  text-align: start;
}
.option span { flex: 1; }
.option.correct { border-color: var(--accent, #17624d); background: var(--soft, #e7f2e9); }
.option.incorrect { border-color: var(--study-error); color: var(--study-error); background: var(--error-bg); }
.skip { margin-top: 6px; color: var(--muted, #576f65); }
kbd {
  display: inline-grid;
  flex: none;
  min-width: 1.35rem;
  min-height: 1.35rem;
  place-items: center;
  padding-inline: 3px;
  border: 1px solid var(--line, #d5e2d9);
  border-radius: 4px;
  color: var(--muted, #576f65);
  font-size: .72rem;
}
.primary kbd { border-color: currentColor; color: inherit; }

.actions, .spell, .result, .grades {
  display: flex;
  align-items: center;
  justify-content: center;
  gap: 8px;
}
.primary {
  min-height: 40px;
  padding-inline: 15px;
  border-color: var(--accent, #17624d);
  background: var(--accent, #17624d);
  color: var(--on-accent);
  font-weight: 650;
}
.primary:not(:disabled):hover { filter: brightness(.9); }
.hint-button { border-color: var(--line, #d5e2d9); }
.grade { min-width: 0; }
.hint, .sentence {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 6px;
}
.hint {
  max-width: 460px;
  margin: 0 auto 10px;
  padding: 4px 8px 4px 12px;
  background: var(--soft, #e7f2e9);
  text-align: start;
}
.spell { flex-wrap: wrap; }
.spell input { min-width: 0; width: min(100%, 245px); min-height: 40px; padding: 6px 9px; }
.spell input::placeholder { color: var(--muted, #576f65); }
.result { margin-top: 10px; flex-wrap: wrap; }
.error { color: var(--study-error); }
.question .audio-error { margin-top: 8px; font-size: .82rem; }

.details {
  display: grid;
  gap: 10px;
  margin-top: 16px;
  padding: 12px 14px;
  border: 1px solid var(--line, #d5e2d9);
  border-radius: 10px;
  text-align: start;
}
.details h2 { margin-bottom: 3px; font-size: .85rem; font-weight: 700; }
.detail-heading, .pager, .translation { display: flex; align-items: center; gap: 4px; }
.detail-heading, .translation { justify-content: space-between; }
.pager, .translation, .phrases span + span { color: var(--muted, #576f65); }
.pager .tool, .sentence .tool { flex: none; width: 30px; min-height: 30px; }
.pager, .translation { font-size: .84rem; }
.toggle { margin-inline-start: auto; min-height: 30px; color: var(--accent, #17624d); }
.phrases { display: grid; gap: 3px; margin: 0; padding-inline-start: 1.2em; }
.phrases span + span { margin-inline-start: .35em; }

.summary-icon { width: 36px; height: 36px; color: var(--accent, #17624d); }
.summary h1 { font-size: clamp(1.6rem, 4vw, 2.4rem); }
.summary dl {
  display: flex;
  justify-content: center;
  gap: clamp(14px, 5vw, 36px);
  margin-block: 14px;
}
.summary dt { color: var(--muted, #576f65); font-size: .82rem; }
.summary dd { font-size: 1.45rem; font-weight: 700; }

.compact { padding: 10px 12px; }
.compact .toolbar { padding-bottom: 6px; }
.compact .toolbar .tool span { display: none; }
.compact .toolbar .tool { width: 32px; min-height: 32px; padding: 0; }
.compact .question, .compact .summary { padding-top: 9px; }
.compact .prompt { margin-bottom: 8px; }
.compact .word-row h1 { font-size: clamp(1.75rem, 6vw, 2.5rem); }
.compact .details { margin-top: 9px; padding: 8px 10px; }
.compact .option { min-height: 39px; padding-block: 5px; font-size: .9rem; }

@media (max-width: 480px) {
  .grade { flex: 1; gap: 4px; padding-inline: 5px; }
  .option { gap: 5px; padding-inline: 6px; }
}
</style>
