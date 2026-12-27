import type { Window } from '@tauri-apps/api/window'
import { isMobile } from './index'

/** 移动端前后台切换回调，由 Tauri 窗口生命周期事件驱动。 */
export interface MobileLifecycleHandlers {
  /** 应用进入后台或锁屏前调用，用于保存现场并暂停语音。 */
  suspend: () => void
  /** 应用回到前台后调用，用于刷新时间并恢复受控同步。 */
  resume: () => void
}

/** 仅在移动端注册暂停和恢复监听，桌面端继续使用原有托盘事件。 */
export function listenMobileLifecycle(
  window: Pick<Window, 'listen'>,
  handlers: MobileLifecycleHandlers,
): Array<Promise<() => void>> {
  if (!isMobile) return []
  // 冷启动也可能发出恢复事件，仅在进入后台后执行补同步。
  let suspended = false
  /** 系统重复上报相同状态时只处理一次。 */
  function transition(background: boolean) {
    if (suspended === background) return
    suspended = background
    if (background) handlers.suspend()
    else handlers.resume()
  }
  return [
    window.listen<void>('tauri://suspended', () => transition(true)),
    window.listen<void>('tauri://resumed', () => transition(false)),
  ]
}
