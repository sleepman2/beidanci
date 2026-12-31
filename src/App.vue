<script setup lang="ts">
import { computed, nextTick, onMounted, onUnmounted, reactive, ref, shallowRef, watch, watchEffect } from 'vue'
import { getCurrentWindow, LogicalSize } from '@tauri-apps/api/window'
import {
  ArrowLeft, AudioLines, BookOpen, Check, ChevronRight, Cloud, CloudAlert, CloudUpload, Expand, House, Info, LibraryBig,
  LoaderCircle, Moon, Palette, PanelTopClose, Pencil, Pin, PinOff, Plus, Search, Settings2, Star, Sun, Trash2, X,
} from 'lucide-vue-next'
import Dashboard from './Dashboard.vue'
import TaskEditor from './tasks/TaskEditor.vue'
import Study from './study/Study.vue'
import SpeechSettings from './speech/Settings.vue'
import SyncSettings from './sync/Settings.vue'
import About from './settings/About.vue'
import { useSync, type Trigger } from './sync'
import { preload, setStudyVisible, stopSpeech } from './speech'
import ThemeSettings from './themes/Settings.vue'
import { cssVariables, useAppearance } from './themes'
import { useUpdate } from './update'
import { useLibrary } from './store'
import { invoke } from '@tauri-apps/api/core'
import { isAndroid, isMobile } from './platform'
import { listenMobileLifecycle } from './platform/lifecycle'
import { installViewportAdaptation } from './platform/viewport'
import type { Task, TaskForm, Word } from './model'

/** 三个平台共用主导航，页面标识独立于显示文案。 */
const navigation = [
  { id: 'home', label: '今日学习', icon: House },
  { id: 'tasks', label: '学习任务', icon: LibraryBig },
  { id: 'known', label: '熟词本', icon: Star },
  { id: 'settings', label: '我的设置', icon: Settings2 },
] as const
/** 设置列表、子页标题及主导航归属共用这组入口。 */
const settingsEntries = [
  { id: 'speech', label: '发音设置', icon: AudioLines },
  { id: 'sync', label: '同步设置', icon: Cloud },
  { id: 'appearance', label: '外观设置', icon: Palette },
  { id: 'about', label: '关于', icon: Info },
] as const
/** 可导航的主页面和设置子页面。 */
type Page = typeof navigation[number]['id'] | typeof settingsEntries[number]['id']
/** 当前页面，切换时由内容区的键重置滚动位置。 */
const page = ref<Page>('home')
/** 子页面的入口数据也用于标题和返回按钮。 */
const settingsEntry = computed(() => settingsEntries.find(entry => entry.id === page.value))
/** 当前主导航项，打开子页时仍可点击「我的设置」回到列表。 */
const activeMainPage = computed(() => settingsEntry.value ? 'settings' : page.value)
/** 用于导航后将键盘和读屏焦点移到当前标题。 */
const pageHeading = ref<HTMLHeadingElement>()
watch(page, (current, previous) => {
  if (current === 'settings' && settingsEntries.some(entry => entry.id === previous)) {
    const row = document.getElementById(`settings-${previous}`)
    if (row) {
      row.focus({ preventScroll: true })
      return
    }
  }
  pageHeading.value?.focus({ preventScroll: true })
}, { flush: 'post' })
/** 两个模式共用相同的选择控件，窄窗口保留图标和可访问名称。 */
const displayModes = [
  { label: '日间', icon: Sun, mode: 'light' },
  { label: '夜间', icon: Moon, mode: 'dark' },
] as const
/** 外观设置页和顶部快捷按钮共用同一个已保存的外观。 */
const appearance = useAppearance()
/** 卸载时移除系统主题监听。 */
let stopWatchingTheme: (() => void) | undefined

watchEffect(() => {
  // 页面、弹窗与浏览器原生控件共用 HTML 根元素的主题。
  const root = document.documentElement
  root.dataset.theme = appearance.scheme
  root.dataset.platform = isMobile ? 'mobile' : 'desktop'
  // 系统状态栏和手势导航区域沿用当前主题，避免夜间模式出现亮色边带。
  const themeColor = document.querySelector<HTMLMetaElement>('meta[name="theme-color"]')
  if (themeColor) themeColor.content = appearance.colors.paper
  for (const [key, color] of Object.entries(cssVariables(appearance.colors))) root.style.setProperty(key, color)
})
/** 共享学习数据。 */
const library = useLibrary()
/** 启动时检查到的可用更新，只在顶部提示条展示。 */
const update = useUpdate()
/** 原生窗口事件同样需要尚未提交的拼写。 */
const study = ref<InstanceType<typeof Study>>()
/** 同步状态在首页和设置页之间共享。 */
const cloud = reactive(useSync(library, () => study.value?.currentDraft()))
/** 发音和同步表单各自判断当前草稿与已保存值是否相同。 */
const speechSettings = ref<InstanceType<typeof SpeechSettings>>()
/** 同步表单只向导航暴露是否有未保存的内容。 */
const syncSettings = ref<InstanceType<typeof SyncSettings>>()
/** 继续编辑会清除这次导航意图，放弃后才真正切页。 */
const pendingPage = ref<Page>()
/** 主导航、返回键和顶部云入口共用一个原生确认框。 */
const discardDialog = ref<HTMLDialogElement>()
/** 原生对话框负责焦点、遮罩和 Escape。 */
const syncDialog = ref<HTMLDialogElement>()
watch(() => cloud.prompt, async question => {
  await nextTick()
  if (question) syncDialog.value?.showModal()
  else syncDialog.value?.close()
})
/** 初次读取结束前避免闪现空任务引导。 */
const ready = ref(false)
/** 启动、同步页进入和手动重试共用在途的状态读取。 */
const syncStatusRequest = shallowRef<Promise<void>>()
/** 在途回读期间的学习变更合并为下一次回读。 */
let syncStatusFollowup = false
watch([() => library.overview, () => Boolean(library.session), () => page.value === 'sync'],
  ([overview, studying, inSync], [previousOverview, wasStudying, wasInSync]) => {
    if (!ready.value || studying || cloud.busy || cloud.configStale) return
    // 只在进入同步页、离开学习或本地概览变化时读取，普通切页不查询同步状态。
    const learningChanged = Boolean(cloud.status?.configured && (wasStudying || overview !== previousOverview))
    if ((inSync && !wasInSync) || learningChanged) {
      void refreshSyncStatus(learningChanged).catch(cloud.report)
    }
  })
/** 创建和编辑弹窗共用一个受控状态。 */
const editor = shallowRef<{ task: Task | null, pickBook: boolean }>()
/** 需要二次确认删除的目标，按任务主键区分同名词本。 */
const removing = shallowRef<Task>()
/** 熟词本按拼写和中文释义检索。 */
const query = ref('')
/** 使用活动词本补全熟词的大小写和释义。 */
const knownWords = computed(() => {
  const words = new Map(library.data?.words.map(word => [word.key, word]))
  const term = query.value.trim().toLowerCase()
  return library.overview.mastered.map(key => ({
    key, word: words.get(key)?.word ?? key, meaning: words.get(key)?.meaning ?? '',
  })).filter(item => item.key.includes(term) || item.meaning.toLowerCase().includes(term))
})
/** 紧凑窗口与置顶可独立切换。 */
const compact = ref(false)
/** 记录系统已经接受的置顶设置。 */
const pinned = ref(false)
/** 显示实际注册结果。 */
const hotkey = ref(false)
/** 还原浮窗前的实际窗口尺寸。 */
let normalSize: LogicalSize
/** 使用 Tauri 的当前窗口，浮窗和大窗口共用同一题面。 */
const desktop = getCurrentWindow()
/** 卸载时移除键盘视口监听。 */
let stopViewport: (() => void) | undefined
/** 桌面托盘和移动端生命周期共用同一组监听清理逻辑。 */
const lifecycleListeners: Array<Promise<() => void>> = isMobile
  ? listenMobileLifecycle(desktop, { suspend: suspendMobile, resume: resumeMobile })
  : [
      // 托盘隐藏不一定触发网页可见性事件，直接监听桌面窗口的切换。
      desktop.listen<boolean>('study-visible', event => setStudyVisible(event.payload)),
      // 接管退出前先注册监听，避免用户请求退出时遗漏保存。
      desktop.listen<Trigger>('sync-trigger', event => {
        void cloud.trigger(event.payload).catch(cloud.report)
      }),
    ]

/** 进入后台前暂停发音并保存草稿，已配置且开启开关时同时尝试同步。 */
function suspendMobile() {
  setStudyVisible(false)
  stopSpeech()
  syncTime()
  void cloud.trigger('hide').catch(cloud.report)
}

/** 回到前台后刷新日期并恢复后台准备，返回前台同步由现有队列合并重复请求。 */
function resumeMobile() {
  syncTime()
  setStudyVisible(true)
  void cloud.trigger('show').catch(cloud.report)
}

/** 把离开有改动的设置页延迟到用户确认，未改动时直接切页。 */
function navigate(target: Page) {
  if (target === page.value || pendingPage.value) return
  if (speechSettings.value?.hasUnsavedChanges || syncSettings.value?.hasUnsavedChanges) {
    pendingPage.value = target
    discardDialog.value?.showModal()
  } else page.value = target
}

/** 取消时保留原页面和草稿，放弃时由原来的切页卸载表单。 */
function closeDiscard(discard = false) {
  const target = pendingPage.value
  pendingPage.value = undefined
  discardDialog.value?.close()
  if (discard && target) page.value = target
}

/** 已配置时留在当前页立即同步，未配置时直达同步设置。 */
function cloudShortcut() {
  if (cloud.status?.configured && !cloud.configStale) void cloud.sync()
  else navigate('sync')
}

/** 共用同步状态读取，只有新的学习变更需要在当前读取结束后补读。 */
function refreshSyncStatus(learningChanged = false) {
  if (syncStatusRequest.value) {
    syncStatusFollowup ||= learningChanged
    return syncStatusRequest.value
  }
  const missingStatus = !cloud.status
  syncStatusRequest.value = cloud.refresh().then(() => {
    // 首次读取失败也可从同步页恢复，读回状态后清除原来的读取错误。
    if (missingStatus && cloud.status) {
      cloud.failed = false
      cloud.message = ''
    }
  }).finally(() => {
    syncStatusRequest.value = undefined
    if (!syncStatusFollowup) return
    syncStatusFollowup = false
    // 补读仍受学习和同步状态约束，配置过期时等待用户重试。
    if (!ready.value || library.session || cloud.busy || cloud.configStale || !cloud.status?.configured) return
    void refreshSyncStatus().catch(cloud.report)
  })
  return syncStatusRequest.value
}

/** Android 返回键优先交给最上层弹窗、学习页或子页面，首页保留系统退后台行为。 */
function handleBack(event: Event) {
  const dialogs = document.querySelectorAll<HTMLDialogElement>('dialog[open]')
  const dialog = dialogs[dialogs.length - 1]
  if (dialog) {
    event.preventDefault()
    dialog.dispatchEvent(new Event('cancel', { cancelable: true }))
    return
  }
  const menu = 'hidePopover' in HTMLElement.prototype && document.querySelector<HTMLElement>('[popover]:popover-open')
  if (menu) {
    event.preventDefault()
    menu.hidePopover()
    return
  }
  if (library.session) {
    event.preventDefault()
    const activeStudy = study.value
    if (activeStudy) activeStudy.back()
    else void library.leave(undefined)
    return
  }
  if (removing.value) {
    event.preventDefault()
    removing.value = undefined
    return
  }
  if (page.value !== 'home') {
    event.preventDefault()
    navigate(settingsEntry.value ? 'settings' : 'home')
  }
}

/** 后台返回时刷新日期和复习到期数。 */
function syncTime() {
  library.now = Date.now()
}

/** 下一张卡片到期或跨天时才更新首页。 */
watch(() => [library.now, library.counts.next], (_, __, onCleanup) => {
  const midnight = new Date(library.now).setHours(24, 0, 0, 0)
  const next = Math.min(midnight, library.counts.next)
  const timer = window.setTimeout(syncTime, Math.max(1, next - Date.now()))
  onCleanup(() => window.clearTimeout(timer))
}, { immediate: true })

/** 初始化本地任务，错误时保留重试入口。 */
async function load() {
  ready.value = await library.init()
  if (!ready.value) return
  try {
    await Promise.all(lifecycleListeners)
    if (!isMobile) await invoke('exit_ready')
    await refreshSyncStatus()
    await cloud.trigger('startup')
  } catch (reason) {
    cloud.report(reason)
  }
}

onMounted(async () => {
  stopViewport = installViewportAdaptation()
  window.addEventListener('focus', syncTime)
  if (isAndroid) window.addEventListener('beidanci-back', handleBack)
  void load()
  if (!isMobile) void invoke<boolean>('hotkey_enabled').then(enabled => { hotkey.value = enabled })
  // 在首次显示前恢复主题，避免夜间启动时闪白。读取失败时仍显示日间界面和错误提示。
  stopWatchingTheme = appearance.watchSystemTheme()
  await appearance.init()
  await nextTick()
  if (!isMobile) await desktop.show()
  // 窗口显示后再检查更新，网络慢或失败都不影响首帧和启动流程。
  void update.check()
})
onUnmounted(() => {
  syncStatusFollowup = false
  preload([])
  stopSpeech()
  cloud.dispose()
  stopViewport?.()
  if (isAndroid) window.removeEventListener('beidanci-back', handleBack)
  for (const listener of lifecycleListeners) void listener.then(unlisten => unlisten()).catch(() => {})
  window.removeEventListener('focus', syncTime)
  stopWatchingTheme?.()
})

/** 切换迷你面板时保存正常窗口的逻辑尺寸，兼容不同系统缩放。 */
async function resize() {
  if (isMobile) return
  try {
    if (!compact.value) {
      if (await desktop.isMaximized()) await desktop.unmaximize()
      normalSize = (await desktop.innerSize()).toLogical(await desktop.scaleFactor())
    }
    await desktop.setSize(compact.value ? normalSize : new LogicalSize(420, 620))
    compact.value = !compact.value
    await desktop.center()
  } catch (reason) {
    library.error = '窗口尺寸切换失败，' + String(reason)
  }
}

/** 系统操作成功后再变更按钮状态。 */
async function pin() {
  if (isMobile) return
  try {
    await desktop.setAlwaysOnTop(!pinned.value)
    pinned.value = !pinned.value
  } catch (reason) {
    library.error = '置顶失败，' + String(reason)
  }
}

/** 首页可直接打开选书页，编辑既有任务时沿用原词本。 */
function edit(task: Task | null = null, pickBook = false) {
  library.error = ''
  editor.value = { task, pickBook }
}

/** 创建成功直接回到新任务首页，编辑则留在任务管理页。 */
async function save(form: TaskForm, book: string, words: Word[]) {
  const id = editor.value?.task?.id
  if (await library.saveTask(id, form, book, words)) {
    editor.value = undefined
    if (!id) navigate('home')
  }
}

/** 切换任务后显示其独立的学习和复习队列。 */
async function selectTask(id: number) {
  if (await library.select(id)) navigate('home')
}

/** 只删除确认框里指定的任务及其关联记录。 */
async function confirmDelete() {
  if (removing.value && await library.deleteTask(removing.value.id)) removing.value = undefined
}
</script>

<template>
  <div class="shell" :class="{ studying: library.session }">
    <aside v-if="!library.session">
      <div class="brand"><span><BookOpen :size="24" /></span>拾词</div>
      <nav aria-label="主导航">
        <button v-for="entry in navigation" :key="entry.id" type="button" :class="{ active: activeMainPage === entry.id }"
          :aria-current="activeMainPage === entry.id ? 'page' : undefined" :disabled="library.busy" @click="navigate(entry.id)">
          <component :is="entry.icon" :size="19" aria-hidden="true" />{{ entry.label }}
        </button>
      </nav>
      <div class="shortcut" v-if="hotkey"><small>显示或隐藏窗口</small><kbd>Ctrl</kbd> + <kbd>Alt</kbd> + <kbd>B</kbd></div>
    </aside>
    <main>
      <header class="page-head">
        <div v-if="!library.session" class="page-title">
          <button v-if="settingsEntry" class="icon-btn" type="button" title="返回我的设置" aria-label="返回我的设置"
            @click="navigate('settings')"><ArrowLeft :size="19" aria-hidden="true" /></button>
          <h1 ref="pageHeading" tabindex="-1">{{ settingsEntry?.label ?? navigation.find(entry => entry.id === page)?.label }}</h1>
          <small v-if="page === 'home'">{{ new Date(library.now).toLocaleDateString('zh-CN', { month: 'long', day: 'numeric', weekday: 'long' }) }}</small>
        </div>
        <span v-else class="study-name">{{ library.data?.task.name }}</span>
        <div class="row">
          <button v-if="page !== 'sync' && ((cloud.status?.configured && !cloud.configStale) || !library.session)"
            class="icon-btn" :class="{ 'sync-error': cloud.failed }" :disabled="cloud.busy || library.busy"
            :title="cloud.label" :aria-label="cloud.label"
            @click="cloudShortcut">
            <LoaderCircle v-if="cloud.busy" class="sync-spinner" :size="17"/>
            <CloudAlert v-else-if="cloud.failed" :size="18"/>
            <CloudUpload v-else-if="cloud.status?.pending" :size="18"/>
            <Cloud v-else :size="18"/>
          </button>
          <div v-if="page !== 'appearance'" class="mode-picker" role="group" aria-label="显示模式">
            <button v-for="option in displayModes" :key="option.label" type="button"
              :title="option.label + '模式'" :aria-label="option.label + '模式'"
              :aria-pressed="appearance.prefs.mode === option.mode" :disabled="appearance.saving"
              @click="appearance.setMode(option.mode)">
              <component :is="option.icon" :size="16" aria-hidden="true" />
              <span>{{ option.label }}</span>
            </button>
          </div>
          <button v-if="!isMobile" class="icon-btn" :class="{ selected: pinned }" :title="pinned ? '取消置顶' : '窗口置顶'" @click="pin">
            <component :is="pinned ? PinOff : Pin" :size="17"/>
          </button>
          <button v-if="!isMobile" class="icon-btn" :title="compact ? '恢复大窗口' : '迷你窗口'" @click="resize">
            <component :is="compact ? Expand : PanelTopClose" :size="18"/>
          </button>
        </div>
      </header>
      <div v-if="update.visible && update.info" class="notice row update-notice" role="status">
        <span class="update-text">发现新版本 {{ update.info.tag }}</span>
        <span class="update-actions">
          <a class="update-link" :href="update.info.url" target="_blank" rel="noopener">查看更新</a>
          <button class="update-ignore" type="button" @click="update.ignore()">忽略此版本</button>
          <button class="icon-btn" type="button" title="关闭提示" aria-label="关闭提示" @click="update.dismiss()"><X :size="16"/></button>
        </span>
      </div>
      <div v-if="library.error && !editor" class="notice row" role="alert">
        {{ library.error }}
        <button v-if="!ready" class="secondary" @click="load">重试</button>
        <button v-else class="icon-btn" title="关闭提示" @click="library.error = ''"><X :size="16"/></button>
      </div>
      <div v-if="appearance.error && !editor" class="notice row" role="alert">
        {{ appearance.error }}
        <button class="icon-btn" title="关闭提示" @click="appearance.error = ''"><X :size="16"/></button>
      </div>
      <Study v-if="library.session && library.data" ref="study" :session="library.session" :data="library.data"
        :compact="compact" :busy="library.busy" :can-undo="!!library.beforeMark"
        :has-next="(library.session.mode === 'learn' ? library.counts.remaining : library.counts.due) > 0"
        @answer="library.grade" @update="library.update" @mark="library.mark" @undo="library.undo"
        @exit="library.leave" @next="library.begin(library.session.mode)" />
      <div v-else-if="ready" :key="page" class="scroll">
        <div class="content">
          <Dashboard v-if="page === 'home'" @create="edit(null, $event)"/>
          <template v-else-if="page === 'tasks'">
            <div class="row section-head">
              <span>共 {{ library.overview.tasks.length }} 个任务</span>
              <button class="primary" :disabled="library.busy" @click="edit()"><Plus :size="17"/>创建任务</button>
            </div>
            <div v-if="!library.overview.tasks.length" class="empty">创建任务后，就能在这里管理词本和学习偏好。</div>
            <article v-for="task in library.overview.tasks" :key="task.id" class="card task-row row">
              <button class="task-info" :disabled="library.busy" @click="selectTask(task.id)">
                <b>{{ task.name }}<small v-if="task.id === library.data?.task.id" class="current"><Check :size="13"/>当前</small></b>
                <small>{{ task.book }} · 每组 {{ task.batch }} 词 · {{ task.random ? '随机' : '顺序' }}{{ task.spelling ? ' · 拼写' : '' }}</small>
              </button>
              <button class="icon-btn" title="编辑任务" :disabled="library.busy" @click="edit(task)"><Pencil :size="17"/></button>
              <button class="icon-btn" title="删除任务" :disabled="library.busy" @click="removing = task"><Trash2 :size="17"/></button>
              <div v-if="removing?.id === task.id" class="delete-box">
                <p>删除「{{ task.name }}」及其学习进度、复习计划和答题记录？</p>
                <button class="secondary" :disabled="library.busy" @click="removing = undefined">取消</button>
                <button class="secondary delete-action" :disabled="library.busy" @click="confirmDelete">确认删除</button>
              </div>
            </article>
          </template>
          <template v-else-if="page === 'known'">
            <div class="row section-head">
              <span>全局熟词 {{ library.mastered.size }}</span>
              <label class="search"><Search :size="16"/><input v-model="query" type="search" placeholder="搜索熟词" /></label>
            </div>
            <div v-if="!knownWords.length" class="empty">{{ query ? '没有匹配的熟词' : '学习时点击星标，所有任务都会跳过这个词。' }}</div>
            <section v-else class="card known-list">
              <div v-for="item in knownWords" :key="item.key" class="row">
                <div><b lang="en">{{ item.word }}</b><small>{{ item.meaning }}</small></div>
                <button class="secondary" :disabled="library.busy" @click="library.unmark(item.key)">取消标熟</button>
              </div>
            </section>
          </template>
          <ul v-else-if="page === 'settings'" class="card preferences settings-list" aria-label="设置项目">
            <li v-for="entry in settingsEntries" :key="entry.id">
              <button :id="`settings-${entry.id}`" type="button" class="settings-entry" @click="navigate(entry.id)">
                <component :is="entry.icon" :size="20" aria-hidden="true" />
                <span>{{ entry.label }}</span>
                <ChevronRight :size="18" aria-hidden="true" />
              </button>
            </li>
          </ul>
          <section v-else-if="page === 'speech'" class="card preferences"><SpeechSettings ref="speechSettings" /></section>
          <template v-else-if="page === 'sync'">
            <div v-if="cloud.configStale || (!cloud.status && cloud.failed)" class="notice row sync-status-error" role="alert">
              {{ cloud.message || '无法读取同步设置。' }}
              <button class="secondary" type="button" :disabled="cloud.busy || !!syncStatusRequest"
                @click="refreshSyncStatus().catch(cloud.report)">重试</button>
            </div>
            <SyncSettings v-else-if="cloud.status" ref="syncSettings" :state="cloud.status"
              :busy="cloud.busy || library.busy"
              :message="cloud.message" :failed="cloud.failed" :history="cloud.status.history"
              @save="(config, secret) => cloud.configure(config, secret, true)"
              @test="(config, secret) => cloud.configure(config, secret, false)"
              @sync="cloud.sync()" @restore="id => cloud.sync(id)" @disconnect="cloud.disconnect()" />
          </template>
          <ThemeSettings v-else-if="page === 'appearance'" />
          <About v-else-if="page === 'about'" />
        </div>
      </div>
    </main>
    <TaskEditor v-if="editor" :task="editor.task" :pick-book="editor.pickBook" :busy="library.busy" :error="library.error"
      @save="save" @close="editor = undefined; library.error = ''" />
    <dialog ref="discardDialog" class="app-dialog sync-dialog" aria-labelledby="discard-settings-title"
      @cancel.prevent="closeDiscard()">
      <h2 id="discard-settings-title">放弃未保存的设置？</h2>
      <p>离开后，本次修改将不会保存。</p>
      <button class="primary" type="button" autofocus @click="closeDiscard()">继续编辑</button>
      <button class="secondary" type="button" @click="closeDiscard(true)">放弃修改</button>
    </dialog>
    <dialog ref="syncDialog" class="app-dialog sync-dialog" aria-labelledby="sync-title"
      @cancel.prevent="cloud.prompt?.answer('cancel')">
      <template v-if="cloud.prompt">
        <h2 id="sync-title">{{ cloud.prompt.title }}</h2>
        <p>{{ cloud.prompt.detail }}</p>
        <button v-for="(label, key, index) in cloud.prompt.options" :key="key"
          :class="index === 0 ? 'primary' : 'secondary'" @click="cloud.prompt?.answer(key)">{{ label }}</button>
      </template>
    </dialog>
  </div>
</template>

<style scoped>
.settings-list { list-style: none; margin: 0; padding: 4px 12px; }
.settings-list li + li { border-top: 1px solid var(--line); }
.settings-entry { display: flex; align-items: center; gap: 12px; width: 100%; min-height: 50px; padding: 8px; border-radius: 8px; text-align: start; }
.settings-entry:hover { background: var(--subtle); }
.settings-entry span { flex: 1; }
.settings-entry svg { color: var(--muted); }
.settings-entry:focus-visible { outline: 2px solid var(--accent); outline-offset: -2px; }
.sync-status-error { margin-inline: 0; }
.sync-error { color: var(--error); }
.sync-spinner { animation: rotate 1s linear infinite; }
@keyframes rotate { to { transform: rotate(360deg); } }
.sync-dialog { width: min(400px, 90%); padding: 24px; }
.sync-dialog p { margin: 16px 0; white-space: pre-line; overflow-wrap: anywhere; line-height: 1.7; }
.sync-dialog button { width: 100%; margin-top: 8px; }
.update-notice { flex-wrap: wrap; background: var(--soft); color: var(--ink); }
.update-text { min-width: 0; }
.update-actions { display: inline-flex; align-items: center; gap: 10px; flex-wrap: wrap; justify-content: flex-end; }
.update-link { color: var(--accent); font-weight: 600; text-decoration: none; white-space: nowrap; }
.update-link:hover { text-decoration: underline; }
.update-ignore { color: var(--muted); font-size: 13px; white-space: nowrap; }
.update-ignore:hover { color: var(--accent); }
@media (max-width: 570px) {
  .page-title small { display: none; }
}
</style>
