import { invoke } from '@tauri-apps/api/core'
import { computed, nextTick, ref, shallowRef, watch } from 'vue'
import { merge, type Snapshot } from './merge'
import type { Config, SettingsState } from './types'
import type { useLibrary } from '../store'
import { isMobile } from '../platform'

/** 原生窗口事件与自动同步开关一一对应。 */
export type Trigger = 'startup' | 'show' | 'hide' | 'exit'
/** 恢复点按同步目录隔离，表单在配置变更确认后重新回填。 */
export type Status = SettingsState & {
  /** 本机保存的历史版本。 */
  history: { id: string, at: number }[]
  /** 前端记录的配置写入版本，凭据更新也会产生新版本。 */
  configRevision: number
}
/** 预览、合并和提交共用同一对版本。 */
interface Comparison {
  /** 后端保存词本和远程版本的本次凭据。 */
  token: string
  /** 当前学习数据。 */
  local: Snapshot
  /** 上次同步的共同基线。 */
  base: Snapshot | null
  /** 新目录尚未发布清单。 */
  remote: Snapshot | null
}
/** 覆盖整个库与只解决冲突使用不同的选项。 */
type Choice = 'merge' | 'local' | 'remote' | 'cancel' | 'retry' | 'quit' | 'wait'
/** 交由用户决定的同步分支。 */
export interface Prompt {
  /** 当前需要做出的决定。 */
  title: string
  /** 任务规模、冲突位置或网络错误。 */
  detail: string
  /** 按显示顺序列出可行操作。 */
  options: Partial<Record<Choice, string>>
  /** 对话框关闭时取消本次操作。 */
  answer: (choice: Choice) => void
}

/** 显示首次合并或覆盖前双方的数据规模。 */
function summary(data: Snapshot) {
  const learned = data.tasks.reduce((count, task) => count + Object.keys(task.progress).length, 0)
  return data.tasks.length + ' 个任务，已学 ' + learned + ' 词，熟词 ' + data.mastered.length + ' 个'
}

/** 仅对同一轮预览做决定，远端版本冲突后需要重新比对。 */
export async function choose(data: Comparison, ask: (prompt: Omit<Prompt,'answer'>) => Promise<Choice>) {
  const { local, base, remote } = data
  if (!remote) return local
  if (!base && (local.tasks.length || local.mastered.length) && (remote.tasks.length || remote.mastered.length)) {
    const choice = await ask({
      title: '本机和云端都有学习记录',
      detail: '本机有 ' + summary(local) + '\n云端有 ' + summary(remote) +
        '\n各自创建的同名任务会保留两份。覆盖前会在本机保存恢复点。',
      options: { merge: '合并双方数据', remote: '用云端覆盖本机', local: '用本机覆盖云端', cancel: '取消' },
    })
    if (choice === 'cancel') return
    if (choice === 'local') return local
    if (choice === 'remote') return remote
  }
  const result = merge(base, local, remote)
  if (!result.conflicts.length) return result.snapshot
  const choice = await ask({
    title: '部分学习记录有冲突',
    detail: result.conflicts.join('\n') + '\n其余变化会自动合并。覆盖前会在本机保存恢复点。',
    options: { local: '冲突处采用本机', remote: '冲突处采用云端', cancel: '稍后处理' },
  })
  if (choice === 'local' || choice === 'remote') return merge(base, local, remote, choice).snapshot
}

/** 将手动操作、自动触发和退出统一排队，同一时刻只有一轮读写。 */
export function useSync(library: ReturnType<typeof useLibrary>, draft: () => string | undefined) {
  /** 设置页和顶部状态按钮共用最后一次查询。 */
  const status = shallowRef<Status>()
  /** 已确认写入新配置，但尚未成功回读对应的状态和历史。 */
  const configStale = ref(false)
  /** 写入成功后递增，用于识别跨配置变更的旧状态查询。 */
  let configRevision = 0
  /** 最近一次连接、保存或同步的反馈。 */
  const message = ref('')
  /** 最近一次失败保留到下次重试，避免离线时阻断学习。 */
  const failed = ref(false)
  /** 对话框显示时保留当前批次及其版本。 */
  const prompt = shallowRef<Prompt>()
  /** 网络请求和本地应用阶段共用忙碌标志。 */
  const busy = ref(false)
  /** 复用并发到达的同步请求。 */
  let running: Promise<boolean> | undefined
  /** 连接测试和仅保存草稿的操作不能替代进程退出前的同步。 */
  let exchanging = false
  /** 用户再次点击托盘退出时沿用原决定。 */
  let exiting = false
  /** 退出等待超时后显示选择框，正在处理冲突时沿用原来的弹窗。 */
  let deadline: ReturnType<typeof setTimeout> | undefined

  /** 由原生层恢复隐藏的窗口，避免托盘中等待不可见的确认框。 */
  function ask(question: Omit<Prompt,'answer'>) {
    return new Promise<Choice>(resolve => {
      prompt.value = { ...question, answer(choice) {
        prompt.value = undefined
        resolve(choice)
      } }
      if (!isMobile) void invoke('show_sync_prompt').catch(report)
    })
  }

  /** 获取待同步数和恢复点，忽略在配置变更前发出的查询。 */
  async function refresh() {
    const revision = configRevision
    try {
      const fresh = await invoke<Omit<Status, 'configRevision'>>('sync_status')
      if (revision !== configRevision) return
      status.value = { ...fresh, configRevision: revision }
      if (configStale.value) {
        configStale.value = false
        failed.value = false
        message.value = ''
      }
    } catch (error) {
      if (revision === configRevision) throw error
    }
  }

  /** 写入与回读是两步，回读失败后不能继续使用旧目标发起操作。 */
  async function refreshAfterChange() {
    configRevision++
    try {
      await refresh()
    } catch (error) {
      configStale.value = status.value?.configRevision !== configRevision
      throw error
    }
  }

  /** 配置和同步错误统一显示在状态按钮和设置页。 */
  function report(error: unknown) {
    failed.value = true
    message.value = error instanceof Error ? error.message : String(error)
  }

  /** 等待上一题的 SQLite 事务结束再抓取题面。 */
  async function idle() {
    if (library.busy) await new Promise<void>(resolve => {
      const stop = watch(() => library.busy, value => {
        if (!value) {
          stop()
          resolve()
        }
      })
    })
    await nextTick()
  }

  /** 并发发布失败时重新拉取并合并一次，绝不复用旧的覆盖确认。 */
  async function exchange(restore?: string): Promise<boolean> {
    for (let attempt = 0; attempt < 2; attempt++) {
      try {
        const data = await invoke<Comparison | { changed: boolean }>('sync_prepare', { restore: restore ?? null })
        if ('changed' in data) return data.changed
        // 退出等待超时时，先完成用户的退出决定。
        if (prompt.value) await waitForPrompt()
        const snapshot = await choose(data, ask)
        if (!snapshot) throw new Error('已取消同步，本机记录已保留')
        return await invoke<boolean>('sync_finish', { token: data.token, snapshot })
      } catch (reason) {
        await invoke('sync_cancel')
        if (reason !== 'conflict') throw reason
        if (restore) throw new Error('其他设备刚更新了云端，请重新确认要恢复的版本')
      }
    }
    throw new Error('其他设备正在更新云端，请稍后重试')
  }

  /** 等待退出超时对话框关闭，避免与数据冲突选择相互覆盖。 */
  function waitForPrompt() {
    return new Promise<void>(resolve => {
      const stop = watch(prompt, value => {
        if (!value) {
          stop()
          resolve()
        }
      })
    })
  }

  /** 先落盘草稿，只有学习数据发生变化时才刷新题面。 */
  async function perform(restore?: string, localOnly = false) {
    exchanging = !localOnly
    await idle()
    let error: unknown
    const saved = await library.synchronize(draft(), async () => {
      if (localOnly) return false
      try {
        return await exchange(restore)
      } catch (reason) {
        error = reason
        return false
      }
    })
    if (!saved) throw new Error(library.error || '本机学习记录保存失败')
    if (error) throw error
    if (!localOnly) {
      await refresh()
      message.value = restore ? '已恢复并同步' : '已同步'
    }
  }

  /** 共享在途任务，错误后允许再次触发。 */
  function run(operation: () => Promise<void>) {
    if (running) return running
    busy.value = true
    // 配置过期时，后台或退出仍可保存本机进度，并保留回读错误。
    if (!configStale.value) {
      failed.value = false
      message.value = ''
    }
    running = operation().then(() => true).catch(error => {
      report(error)
      return false
    }).finally(() => {
      running = undefined
      exchanging = false
      busy.value = false
    })
    return running
  }

  /** 使用保存过的配置立即同步，恢复操作复用同一发布路径。 */
  function sync(restore?: string): Promise<boolean> {
    if (configStale.value) return Promise.resolve(false)
    if (running && !exchanging) {
      return running.then(() => status.value?.configured ? sync(restore) : false)
    }
    return run(() => perform(restore))
  }

  /** 测试不持久化，保存成功后立即比较双方数据。 */
  function configure(config: Config, secret: string, save: boolean) {
    if (configStale.value) return Promise.resolve(false)
    return run(async () => {
      await invoke('sync_configure', { config, secret, save })
      if (save) {
        await refreshAfterChange()
        await perform()
      } else message.value = '连接测试成功'
    })
  }

  /** 移除本机服务授权后，恢复未配置状态。 */
  function disconnect() {
    if (configStale.value) return Promise.resolve(false)
    return run(async () => {
      await invoke('sync_disconnect')
      await refreshAfterChange()
      message.value = '已断开同步服务'
    })
  }

  /** 连接测试结束后再检查退出开关，避免把测试成功当作进度已保存。 */
  async function saveBeforeExit() {
    if (running && !exchanging) await running
    if (!exiting) return false
    return running ?? run(() => perform(undefined, configStale.value || !status.value?.configured || !status.value.config.exit))
  }

  /** 超时后仍允许继续等待，用户选择直接退出时已提交的进度可在下次同步。 */
  async function quit() {
    if (exiting) return
    exiting = true
    try {
      while (exiting) {
        const work = saveBeforeExit()
        deadline = setTimeout(() => {
          if (prompt.value || !exiting) return
          void ask({ title: '同步仍在进行', detail: '直接退出后，下次同步会重新检查本机和云端进度。',
            options: { wait: '继续等待', quit: '直接退出', cancel: '取消退出' } }).then(choice => {
            if (choice === 'cancel') exiting = false
            if (choice === 'quit') {
              exiting = false
              void invoke('finish_exit')
            }
          })
        }, 5000)
        const done = await work
        clearTimeout(deadline)
        if (prompt.value) await waitForPrompt()
        if (!exiting) return
        if (done) return await invoke('finish_exit')
        const decision = await ask({ title: '退出前保存或同步失败', detail: message.value,
          options: { retry: '重试', quit: '直接退出', cancel: '取消退出' } })
        if (decision === 'quit') return await invoke('finish_exit')
        if (decision !== 'retry') return
      }
    } finally {
      clearTimeout(deadline)
      exiting = false
    }
  }

  /** 未启用联网同步时仍在退出和收起窗口前保存输入。 */
  async function trigger(event: Trigger) {
    if (isMobile && event === 'exit') return
    if (event === 'exit') return quit()
    if (exiting) return
    if (!configStale.value && status.value?.configured && status.value.config[event]) await sync()
    else if (event === 'hide') {
      if (running && !exchanging) await running
      if (!exiting) await run(() => perform(undefined, true))
    }
  }

  /** 首页显示最近状态，详细错误由同步设置呈现。 */
  const label = computed(() => {
    if (busy.value) return exchanging ? '正在同步' : '正在处理'
    if (failed.value) return message.value
    if (!status.value?.configured) return '配置数据同步'
    if (status.value.pending) return '待同步 ' + status.value.pending + ' 条，点击立即同步'
    return status.value.lastSync ? '上次同步 ' + new Date(status.value.lastSync).toLocaleString() : '立即同步'
  })

  /** 窗口卸载时释放计时器和等待用户的对话框。 */
  function dispose() {
    clearTimeout(deadline)
    prompt.value?.answer('cancel')
  }
  return { status, configStale, message, failed, prompt, busy, label, refresh, report, sync, configure, disconnect, trigger, dispose }
}
