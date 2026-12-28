/** 当前 Tauri 构建目标，桌面构建未注入时按桌面处理。 */
const platform = String(import.meta.env.TAURI_ENV_PLATFORM ?? '').toLowerCase()
/** 是否为 Linux 桌面构建，用于显示对应的凭据说明。 */
export const isLinux = platform === 'linux'
/** 是否运行在 Android 原生外壳中。 */
export const isAndroid = platform === 'android'
/** 是否运行在移动端外壳中，用于隐藏桌面窗口能力并启用触屏布局。 */
export const isMobile = isAndroid || platform === 'ios'
