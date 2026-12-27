import { isMobile } from './index'

/** 手机键盘和软导航栏出现时，把可视区域同步给 CSS 布局变量。 */
export function installViewportAdaptation(): () => void {
  if (!isMobile || typeof window === 'undefined' || typeof document === 'undefined') return () => {}

  const root = document.documentElement
  /** 输入框聚焦后延迟滚动，等待 WebView 完成键盘弹出后的可视区域变化。 */
  let focusTimer: number | undefined

  /** 使用 visualViewport 优先计算键盘占用的高度，避免仅依赖窗口高度。 */
  function updateViewport() {
    const viewport = window.visualViewport
    const height = viewport?.height ?? window.innerHeight
    const width = viewport?.width ?? window.innerWidth
    const keyboard = Math.max(0, window.innerHeight - height - (viewport?.offsetTop ?? 0))
    root.style.setProperty('--app-height', `${Math.round(height)}px`)
    root.style.setProperty('--app-width', `${Math.round(width)}px`)
    root.style.setProperty('--keyboard-height', `${Math.round(keyboard)}px`)
    const focused = document.activeElement
    const editing = focused instanceof HTMLElement && focused.matches('input, textarea, select, [contenteditable]')
    root.dataset.keyboard = editing && keyboard > 120 ? 'open' : 'closed'
  }

  /** 聚焦输入控件时滚到可视区域中央，避免被键盘或底部导航遮住。 */
  function keepFocusedFieldVisible(event: FocusEvent) {
    const target = event.target
    if (!(target instanceof HTMLElement) || !target.matches('input, textarea, select, [contenteditable]')) return
    window.clearTimeout(focusTimer)
    focusTimer = window.setTimeout(() => {
      if (typeof target.scrollIntoView === 'function') target.scrollIntoView({ block: 'center', behavior: 'auto' })
    }, 60)
  }

  updateViewport()
  window.visualViewport?.addEventListener('resize', updateViewport)
  window.visualViewport?.addEventListener('scroll', updateViewport)
  window.addEventListener('resize', updateViewport)
  window.addEventListener('orientationchange', updateViewport)
  window.addEventListener('focusin', keepFocusedFieldVisible)

  /** 卸载页面时移除键盘和视口监听，避免残留全局事件与样式。 */
  return () => {
    window.clearTimeout(focusTimer)
    window.visualViewport?.removeEventListener('resize', updateViewport)
    window.visualViewport?.removeEventListener('scroll', updateViewport)
    window.removeEventListener('resize', updateViewport)
    window.removeEventListener('orientationchange', updateViewport)
    window.removeEventListener('focusin', keepFocusedFieldVisible)
    root.style.removeProperty('--app-height')
    root.style.removeProperty('--app-width')
    root.style.removeProperty('--keyboard-height')
    delete root.dataset.keyboard
  }
}
