import { invoke } from '@tauri-apps/api/core'
import { defineStore } from 'pinia'
import { computed, ref } from 'vue'

/** 后端确认的可用更新，仅包含提示条需要展示的信息。 */
export type UpdateInfo = {
  /** release 标签原文，例如 v0.2.8，直接展示给用户。 */
  tag: string
  /** 归一化后的版本号，例如 0.2.8，忽略此版本时回传给后端。 */
  version: string
  /** release 页面地址，由系统浏览器打开。 */
  url: string
}

/** 启动时检查一次 GitHub 最新 release，并把结果投影为顶部提示条的状态。 */
export const useUpdate = defineStore('update', () => {
  /** 后端确认有更新时的版本信息，无更新或检查失败时保持 null。 */
  const info = ref<UpdateInfo | null>(null)
  /** 本次会话是否点过关闭；只在内存中，重启后自然恢复提示。 */
  const dismissed = ref(false)
  /** 有更新且本次会话未关闭时才显示提示条。 */
  const visible = computed(() => Boolean(info.value) && !dismissed.value)

  /** 检查最新 release；网络不可达、超时或后端异常都静默放弃，不打扰学习。 */
  async function check(): Promise<void> {
    try {
      info.value = await invoke<UpdateInfo | null>('update_check')
    } catch {
      // 检查失败按无更新处理，避免把网络波动变成启动错误提示。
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

  return { info, dismissed, visible, check, ignore, dismiss }
})
