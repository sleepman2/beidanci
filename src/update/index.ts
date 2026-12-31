import { invoke } from '@tauri-apps/api/core'
import { defineStore } from 'pinia'
import { computed, ref } from 'vue'

/** 后端确认的新版信息，供启动提示和关于页共同使用。 */
export type UpdateInfo = {
  /** release 标签原文，例如 v0.2.8，直接展示给用户。 */
  tag: string
  /** 归一化后的版本号，例如 0.2.8，忽略此版本时回传给后端。 */
  version: string
  /** release 页面地址，由系统浏览器打开。 */
  url: string
  /** 仅用于抑制启动提示，手动检查仍展示该版本。 */
  ignored: boolean
}

/** 关于页的手动检查状态，只有确认有新版时才带发布信息。 */
type ManualUpdateState =
  /** 尚未发起手动检查。 */
  | { status: 'idle' }
  /** 已发出请求，等待结果。 */
  | { status: 'checking' }
  /** 远端返回了可比较的相同或更旧正式版。 */
  | { status: 'current' }
  /** 本次检查无法确定是否有更新。 */
  | { status: 'error' }
  /** 已确认有新版，包含可打开的发布页。 */
  | { status: 'available'; info: UpdateInfo }

/** 管理启动提示和关于页的手动检查。 */
export const useUpdate = defineStore('update', () => {
  /** 最近一次启动检查发现的未忽略版本。 */
  const info = ref<UpdateInfo | null>(null)
  /** 本次会话是否点过关闭；只在内存中，重启后自然恢复提示。 */
  const dismissed = ref(false)
  /** 有更新且本次会话未关闭时才显示提示条。 */
  const visible = computed(() => Boolean(info.value) && !dismissed.value)
  /** 状态属于 store，离开关于页后请求仍能完成并保留结果。 */
  const manual = ref<ManualUpdateState>({ status: 'idle' })
  /** 启动和手动检查共用的在途请求，结束后可再次查询。 */
  let inFlight: Promise<UpdateInfo | null> | undefined

  /** 只去重原始请求，让各入口独立处理返回结果。 */
  function queryLatest(): Promise<UpdateInfo | null> {
    inFlight ??= invoke<UpdateInfo | null>('update_check').finally(() => {
      inFlight = undefined
    })
    return inFlight
  }

  /** 启动检查只更新提示条，失败时不打扰学习。 */
  async function check(): Promise<void> {
    try {
      /** 取出原始检查结果，过滤已忽略的版本。 */
      const result = await queryLatest()
      info.value = result?.ignored ? null : result
    } catch {
      // 启动失败保持安静，手动检查会单独显示失败。
    }
  }

  /** 手动检查可查看已忽略的版本，结果只展示在关于页。 */
  async function checkManually(): Promise<void> {
    if (manual.value.status === 'checking') return
    manual.value = { status: 'checking' }
    try {
      /** 手动检查直接展示新版，只有成功返回空结果时才显示已是最新版。 */
      const result = await queryLatest()
      manual.value = result ? { status: 'available', info: result } : { status: 'current' }
    } catch {
      manual.value = { status: 'error' }
    }
  }

  /** 记住当前版本不再提示；写入失败时保持提示可见，避免假装已经忽略。 */
  async function ignore(): Promise<void> {
    const current = info.value
    if (!current) return
    try {
      await invoke('update_ignore', { version: current.version })
      dismissed.value = true
    } catch {
      // 忽略失败不打断学习，下次启动会再次提示该版本。
    }
  }

  /** 只关闭本次会话的提示条，不写入任何持久化状态。 */
  function dismiss(): void {
    dismissed.value = true
  }

  return { info, dismissed, visible, manual, check, checkManually, ignore, dismiss }
})
