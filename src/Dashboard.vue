<script setup lang="ts">
import { computed } from 'vue'
import { ArrowRight, BookOpen, CalendarClock, ChevronDown, FileJson, LibraryBig, Plus, RotateCcw } from 'lucide-vue-next'
import { useLibrary } from './store'
import { resumeSession } from './engine'
import { books } from './tasks/books'

/** 由外壳负责弹窗，所有创建入口使用同一个编辑器。 */
const emit = defineEmits<{ create: [pickBook?: boolean] }>()
/** 读取活动任务和已提交的学习进度。 */
const library = useLibrary()
/** 每次恢复排除在其他任务中标熟的单词。 */
const pending = computed(() => {
  const data = library.data
  return {
    learn: data?.learn ? resumeSession(data, data.learn, library.mastered, library.now).queue.length : 0,
    review: data?.review ? resumeSession(data, data.review, library.mastered, library.now).queue.length : 0,
  }
})
/** 用本地日历划分每天，跨夏令时仍按零点分隔。 */
function midnight(time: number, offset = 0) {
  const day = new Date(time)
  day.setDate(day.getDate() + offset)
  return day.setHours(0, 0, 0, 0)
}

/** 一周内每天按完成的单词统计，同一轮多道题只计一次。 */
const week = computed(() => {
  const days = Array.from({ length: 7 }, (_, index) => {
    const date = midnight(library.now, index - 6)
    return { date, label: index === 6 ? '今天' : '周' + '日一二三四五六'[new Date(date).getDay()], learn: 0, review: 0 }
  })
  for (const log of library.overview.logs) {
    if (log.at < days[0].date) continue
    if (!log.complete || log.taskId !== library.data?.task.id) continue
    const day = days.find(d => d.date === midnight(log.at))
    if (day) day[log.mode]++
  }
  return days
})
/** 各列使用相同刻度，空白周也能显示基线。 */
const peak = computed(() => Math.max(1, ...week.value.map(day => day.learn + day.review)))
/** 未来三天按首个到期时间汇总，已到期词由复习按钮展示。 */
const future = computed(() => {
  const days = ['今天稍后', '明天', '后天'].map((label, index) => ({
    label, end: midnight(library.now, index + 1), count: 0,
  }))
  for (const [key, record] of Object.entries(library.data?.progress ?? {})) {
    if (library.mastered.has(key) || record.due <= library.now) continue
    const day = days.find(d => record.due < d.end)
    if (day) day.count++
  }
  return days
})
/** 切换完成后首屏会直接显示新任务的数据。 */
function changeTask(event: Event) {
  void library.select(Number((event.target as HTMLSelectElement).value))
}
</script>

<template>
  <div v-if="library.data" class="dashboard">
    <section class="hero">
      <div class="hero-copy">
        <label class="switcher">
          <span>{{ library.data.task.name }}</span><ChevronDown :size="19"/>
          <select aria-label="切换学习任务" :value="library.data.task.id" :disabled="library.busy" @change="changeTask">
            <option v-for="task in library.overview.tasks" :key="task.id" :value="task.id">{{ task.name }}</option>
          </select>
        </label>
        <p>已完成 <b>{{ library.counts.total - library.counts.remaining }}</b> / {{ library.counts.total }} 词</p>
        <progress :max="library.counts.total" :value="library.counts.total - library.counts.remaining" />
        <small>已学 {{ library.counts.learned }}　熟词 {{ library.counts.known }}　每组 {{ library.data.task.batch }} 词</small>
        <button class="secondary dashboard-create" type="button" :disabled="library.busy"
          @click="emit('create', books.length > 0)">
          <Plus :size="16" aria-hidden="true" />{{ books.length ? '选择内置词库' : '创建学习任务' }}
        </button>
      </div>
    </section>
    <div class="action-grid">
      <button class="card action" :disabled="library.busy || !library.counts.remaining" @click="library.begin('learn')">
        <span class="tile"><BookOpen /></span>
        <span><b>{{ !library.counts.remaining ? '新词已学完' : pending.learn ? '继续学习' : '学习新词' }}</b>
          <small>{{ pending.learn ? '本组剩余 ' + pending.learn : '待学 ' + library.counts.remaining }} 词</small>
        </span>
        <ArrowRight class="arrow"/>
      </button>
      <button class="card action review" :disabled="library.busy || !library.counts.due" @click="library.begin('review')">
        <span class="tile"><RotateCcw /></span>
        <span><b>{{ pending.review ? '继续复习' : '到期复习' }}</b><small>当前待复习 {{ library.counts.due }} 词</small></span>
        <ArrowRight class="arrow"/>
      </button>
    </div>
    <div class="stats-grid">
      <section class="card activity">
        <div class="row">
          <h2>近七天学习</h2>
          <small class="legend"><i/>新学<i/>复习</small>
        </div>
        <div class="chart">
          <div v-for="day in week" :key="day.date" :title="'新学 ' + day.learn + ' 词，复习 ' + day.review + ' 词'">
            <b>{{ day.learn + day.review }}</b>
            <div class="bar">
              <i :style="{ height: day.review / peak * 100 + '%' }"/>
              <i :style="{ height: day.learn / peak * 100 + '%' }"/>
            </div>
            <small>{{ day.label }}</small>
          </div>
        </div>
      </section>
      <section class="card schedule">
        <h2><CalendarClock :size="18"/>复习计划</h2>
        <div v-for="day in future" :key="day.label" class="row">
          {{ day.label }} <span><b>{{ day.count }}</b> 词</span>
        </div>
        <small v-if="Number.isFinite(library.counts.next)">下次到期 {{ new Date(library.counts.next).toLocaleString('zh-CN', { month: 'numeric', day: 'numeric', hour: '2-digit', minute: '2-digit' }) }}</small>
      </section>
    </div>
  </div>
  <div v-else class="dashboard welcome">
    <section class="hero">
      <div class="hero-copy">
        <h2>从第一组单词开始</h2>
        <p>选一本词书，安排自己的学习节奏。</p>
        <button class="primary" @click="emit('create')"><Plus :size="18"/>创建学习任务</button>
      </div>
    </section>
    <section class="card book-info">
      <h2>选择词本</h2>
      <button v-if="books.length" class="row book-option" @click="emit('create', true)">
        <span class="tile"><LibraryBig /></span>
        <span><b>选择内置词库</b><small>{{ books.length }} 本词书 · 离线可用</small></span><ArrowRight class="arrow"/>
      </button>
      <button class="row book-option" @click="emit('create')">
        <span class="tile"><FileJson /></span>
        <span><b>导入本地词本</b><small>支持 JSON 数组和 JSON Lines 文件</small></span><ArrowRight class="arrow"/>
      </button>
    </section>
  </div>
</template>

<style scoped>
.dashboard-create { margin-top: 12px; }
</style>
