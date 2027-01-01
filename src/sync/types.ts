/**
 * 同步配置。WebDAV 使用 endpoint、username、path；
 * S3 使用 endpoint、username（Access Key ID）、region、bucket、path。
 * Git 使用 endpoint（HTTPS 或 SSH 克隆地址）、branch、path。
 * github 仅用于读取旧版 GitHub API 同步配置，设置页会将其展示为 Git 草稿。
 */
export interface Config {
  /** 同步服务类型；github 仅保留用于读取旧配置。 */
  kind: 'webdav' | 's3' | 'git' | 'github'
  /** WebDAV 或 S3 的服务地址，或 Git 仓库的克隆地址。 */
  endpoint: string
  /** WebDAV 账号或 S3 Access Key ID。 */
  username: string
  /** S3 存储桶所在区域。 */
  region: string
  /** S3 存储桶名称。 */
  bucket: string
  /** S3 客户端标识；默认 rclone/v1.6，部分服务按创建密钥时绑定的客户端检查此请求头，清空则不主动发送。 */
  userAgent: string
  /** 旧版 GitHub API 同步的仓库，格式为 owner/repo。 */
  repo: string
  /** Git 同步分支。 */
  branch: string
  /** 远端保存同步数据的目录或路径前缀。 */
  path: string
  /** 应用启动时自动同步。 */
  startup: boolean
  /** 退出应用前同步。 */
  exit: boolean
  /** 收起窗口或应用进入后台时尝试同步。 */
  hide: boolean
  /** 从托盘恢复或应用返回前台时执行同步。 */
  show: boolean
}

/** 同步设置页使用的只读状态快照，由调用方读取和刷新。 */
export interface SettingsState {
  /** 当前生效的同步配置。 */
  config: Config
  /** 是否已经完成首次配置并保存。 */
  configured: boolean
  /** 应用是否保存过密钥，桌面系统 Git 负责的凭据不在此报告。 */
  hasSecret: boolean
  /** 尚待同步的本机变更数量。 */
  pending: number
  /** 最近一次同步的毫秒时间戳，尚未同步时为 null。 */
  lastSync: number | null
}
