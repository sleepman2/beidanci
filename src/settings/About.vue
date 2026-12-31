<script setup lang="ts">
import { getVersion } from '@tauri-apps/api/app'
import { onMounted, ref } from 'vue'
/** 通过 Vite 打包安装程序使用的应用图标。 */
import appIcon from '../../src-tauri/icons/icon.png'
import { useUpdate } from '../update'

/** 复用 store 中的手动检查进度和结果。 */
const update = useUpdate()
/** 当前安装版本，由 Tauri 提供。 */
const version = ref('')

/** 读取运行中的应用版本，读取失败时提示版本未知。 */
async function loadVersion(): Promise<void> {
  try {
    version.value = await getVersion()
  } catch {
    version.value = '未知'
  }
}

onMounted(loadVersion)
</script>

<template>
  <section class="card about" aria-labelledby="about-app-name">
    <div class="about-identity">
      <img :src="appIcon" width="64" height="64" alt="">
      <div>
        <h2 id="about-app-name">拾词</h2>
        <p v-if="version" class="about-version">版本 {{ version }}</p>
      </div>
    </div>
    <div class="about-actions">
      <button class="secondary" type="button" :disabled="update.manual.status === 'checking'" @click="update.checkManually()">
        {{ update.manual.status === 'error' ? '重试检查' : '检查更新' }}
      </button>
      <div class="about-status" role="status" aria-atomic="true">
        <span v-if="update.manual.status === 'checking'">正在检查更新…</span>
        <span v-else-if="update.manual.status === 'available'">发现新版本 {{ update.manual.info.tag }}</span>
        <span v-else-if="update.manual.status === 'current'">已是最新版</span>
        <span v-else-if="update.manual.status === 'error'" class="about-error">无法检查更新，请重试。</span>
      </div>
      <a v-if="update.manual.status === 'available'" class="about-release" :href="update.manual.info.url"
        target="_blank" rel="noopener">查看更新</a>
    </div>
  </section>
</template>

<style scoped>
.about {
  display: grid;
  gap: 1rem;
}

.about-identity,
.about-actions {
  display: flex;
  align-items: center;
  gap: 0.75rem;
}

.about-identity img {
  flex: none;
  object-fit: contain;
}

.about-version,
.about-status {
  color: var(--secondary-ink);
}

.about-actions {
  flex-wrap: wrap;
  overflow-wrap: anywhere;
}

.about-error {
  color: var(--error);
}

.about-release {
  color: var(--accent);
  text-underline-offset: 0.15em;
}
</style>
