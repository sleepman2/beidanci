<script setup lang="ts">
import { BookOpen } from 'lucide-vue-next'
import { cssVariables } from './index'
import type { Palette, Scheme } from './presets'

defineProps<{
  /** 预览使用候选主题的完整配色，避免继承当前窗口的颜色。 */
  colors: Palette
  /** 插画遮罩由预览所属的分组决定。 */
  scheme: Scheme
}>()
</script>

<template>
  <span class="preview" :style="cssVariables(colors)" aria-hidden="true">
    <span class="rail">
      <span class="logo"><BookOpen /></span>
      <i v-for="item in 4" :key="item" />
    </span>
    <span class="overview">
      <span class="theme-illustration" :data-scheme="scheme"><i /><i /><i /></span>
      <span class="actions"><i /><i /></span>
      <span class="bars">
        <i v-for="height in [42, 68, 53, 90, 72, 58, 82]" :key="height" :style="{height: height + '%'}" />
      </span>
    </span>
  </span>
</template>

<style scoped>
.preview {
  container-type: inline-size;
  display: grid;
  grid-template-columns: 23% 1fr;
  width: 100%;
  aspect-ratio: 1.8;
  border-radius: 10px;
  overflow: hidden;
  background: var(--canvas);
  box-shadow: inset 0 0 0 1px var(--line);
}
.rail {
  display: grid;
  align-content: start;
  gap: 2.1cqw;
  padding: 4cqw 2cqw;
  background: var(--paper);
  border-right: 1px solid var(--line);
  box-shadow: inset 1px 0 0 var(--line), inset 0 1px 0 var(--line), inset 0 -1px 0 var(--line);
  border-radius: inherit;
  border-start-end-radius: 0;
  border-end-end-radius: 0;
}
.logo {
  display: grid;
  place-items: center;
  width: 7.6cqw;
  height: 7.6cqw;
  margin: 0 0 2cqw 1.7cqw;
  border-radius: 2cqw;
  background: var(--accent);
  color: var(--on-accent);
}
.logo svg { width: 5.2cqw; height: 5.2cqw; }
.rail i {
  display: flex;
  align-items: center;
  height: 6.2cqw;
  border-radius: 1.5cqw;
  padding-left: 2cqw;
  color: var(--muted);
}
.rail i:first-of-type { color: var(--accent); background: var(--soft); }
.rail i::before, .rail i::after { content: ''; height: 1.6cqw; border-radius: 1cqw; background: currentColor; }
.rail i::before { width: 1.6cqw; margin-right: 1.8cqw; }
.rail i::after { width: 9cqw; opacity: .7; }
.overview { display: grid; grid-template-rows: 2fr 1fr 1.4fr; gap: 2.4cqw; padding: 3.6cqw; }
.theme-illustration, .bars, .actions i { border-radius: 2cqw; }
.theme-illustration { display: grid; align-content: center; gap: 1.8cqw; padding-left: 4cqw; }
.theme-illustration i { width: 18cqw; height: 2.1cqw; background: var(--ink); border-radius: 1cqw; }
.theme-illustration i:nth-child(2) { width: 23cqw; height: 1.3cqw; background: var(--hero-text); opacity: .65; }
.theme-illustration i:last-child { width: 12cqw; height: 3.2cqw; background: var(--accent); }
.actions { display: grid; grid-template-columns: 1fr 1fr; gap: 2.4cqw; }
.actions i, .bars { background: var(--paper); border: 1px solid var(--line); }
.actions i { display: flex; align-items: center; gap: 2.4cqw; padding-left: 2.5cqw; }
.actions i::before { content: ''; width: 4cqw; height: 4cqw; border-radius: 1.2cqw; background: var(--accent); }
.actions i:last-child::before { background: var(--review-ink); }
.actions i::after { content: ''; width: 12cqw; height: 1.5cqw; border-radius: 1cqw; background: var(--secondary-ink); }
.bars { display: flex; align-items: end; justify-content: space-around; padding: 1.4cqw 2cqw; }
.bars i {
  width: 4.2cqw;
  border-radius: .8cqw .8cqw 0 0;
  background: linear-gradient(var(--chart-review) 32%, var(--chart-learn) 32%);
}
</style>
