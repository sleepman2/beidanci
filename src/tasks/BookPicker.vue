<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { ArrowLeft, ChevronRight, Search } from 'lucide-vue-next'
import { books, filterBooks, type BookInfo } from './books'

const emit = defineEmits<{
  /** 返回原任务草稿。 */
  back: []
  /** 一次选择一本，正文由任务编辑器按需加载。 */
  select: [book: BookInfo]
}>()

/** 只展示当前目录实际拥有的分类。 */
const categories = ['全部', ...new Set(books.map(book => book.category))]
/** 搜索和分类可以同时生效。 */
const category = ref('全部')
/** 支持中文书名、考试缩写、教材版本及上游编号。 */
const query = ref('')
/** 搜索时保留目录中的教材册次和书目顺序。 */
const filtered = computed(() => filterBooks(books, category.value, query.value))
/** 长列表切换条件后回到首条，避免跳过前面的搜索结果。 */
const list = ref<HTMLElement>()
watch([category, query], () => list.value?.scrollTo(0, 0))
</script>

<template>
  <section class="picker">
    <header class="row">
      <button class="icon-btn" type="button" aria-label="返回新建任务" autofocus @click="emit('back')">
        <ArrowLeft :size="20" />
      </button>
      <h2 id="task-editor-title">选择内置词库</h2>
      <small role="status">{{ filtered.length }} 本</small>
    </header>
    <label class="search">
      <Search :size="17" />
      <input v-model="query" type="search" aria-label="搜索词库" placeholder="搜索书名、教材版本或考试" />
    </label>
    <div class="filters" role="group" aria-label="词库分类">
      <button v-for="item in categories" :key="item" type="button" :aria-pressed="category === item"
        @click="category = item">{{ item }}</button>
    </div>
    <div ref="list" class="books">
      <button v-for="book in filtered" :key="book.id" type="button" class="row entry" @click="emit('select', book)">
        <span>
          <b>{{ book.title }}</b>
          <small>{{ [book.category, ...book.tags].join(' · ') }} · {{ book.count }} 词</small>
        </span>
        <ChevronRight :size="17" />
      </button>
      <p v-if="!filtered.length" class="empty">没有匹配的词库，请更换关键词或分类。</p>
    </div>
  </section>
</template>

<style scoped>
.picker {
  box-sizing: border-box;
  display: flex;
  flex-direction: column;
  height: min(42rem, calc(100dvh - 2.25rem));
  padding: clamp(1rem, 4vw, 1.5rem);
  gap: 0.75rem;
}
header { margin-left: -0.4rem; gap: 0.375rem; }
h2 { flex: 1; font-size: 1.125rem; }
.search { box-sizing: border-box; width: 100%; background: var(--canvas); }
.search:focus-within { border-color: var(--accent); }
.search input:focus { outline: none; }
.filters { display: flex; flex-wrap: wrap; gap: 0.375rem; }
.filters button {
  border-radius: 0.5rem;
  padding: 0.35rem 0.625rem;
  background: var(--subtle);
  color: var(--secondary-ink);
  font-size: 0.8125rem;
}
.filters button:hover { color: var(--accent); }
.filters button[aria-pressed="true"] { background: var(--accent); color: var(--on-accent); }
.books { overflow-y: auto; border-top: 1px solid var(--line); }
.entry { width: 100%; padding: 0.8rem 0.5rem; text-align: left; font-size: 0.9375rem; }
.entry + .entry { border-top: 1px solid var(--line); }
.entry:hover { background: var(--soft); }
.entry:focus-visible { outline-offset: -2px; }
.entry svg { color: var(--accent); }
.entry small { display: block; margin-top: 0.2rem; }
@media (max-height: 500px) {
  .picker { gap: 0.5rem; padding-block: 0.625rem; }
  .filters { flex-wrap: nowrap; overflow-x: auto; }
  .filters button { flex-shrink: 0; }
}
</style>
