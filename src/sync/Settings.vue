<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, ref, watch } from 'vue'
import { AlertCircle, Cloud, Database, GitBranch, History, Radio, RotateCcw, Save, Unlink } from 'lucide-vue-next'
import type { Config } from './types'
import type { Status } from './index'
import { isAndroid, isLinux, isMobile } from '../platform'

const props = defineProps<{
  /** 主线程提供的同步状态快照。 */
  state: Omit<Status, 'history'>
  /** 主线程是否正在执行保存、测试、同步或恢复。 */
  busy: boolean
  /** 主线程返回的成功或错误反馈。 */
  message: string
  /** 由同步流程明确标识失败，避免从翻译后的文案推断。 */
  failed: boolean
  /** 可恢复的本机历史版本，按新到旧排列。 */
  history: { id: string, at: number }[]
}>()

const emit = defineEmits<{
  /** 保存配置与本次输入的密钥，密钥为空时沿用已保存密钥。 */
  save: [config: Config, secret: string]
  /** 仅测试连接，不保存配置。 */
  test: [config: Config, secret: string]
  /** 立即比较并同步。 */
  sync: []
  /** 恢复到指定历史版本并同步。 */
  restore: [id: string]
  /** 断开同步服务。 */
  disconnect: []
}>()

/** 同步服务类型及其入口和字段说明。 */
const providers = [
  {
    kind: 'webdav', label: 'WebDAV', icon: Cloud,
    hint: '使用支持 WebDAV 的网盘或自建服务，填写服务地址与 WebDAV 账号。',
    secretLabel: '密码或应用专用密码',
    secretHint: '输入密码或应用专用密码',
  },
  {
    kind: 's3', label: 'S3 兼容存储', icon: Database,
    hint: '使用 Amazon S3、Cloudflare R2、MinIO 等服务，填写服务地址、Access Key ID 与存储桶。',
    secretLabel: 'Secret Access Key',
    secretHint: '输入与 Access Key ID 配对的 Secret Access Key。',
  },
  {
    kind: 'git', label: 'Git 仓库', icon: GitBranch,
    hint: '可连接 GitHub、Gitee 或自建 Git 服务。请使用有推送权限的私有仓库。',
    secretLabel: '',
    secretHint: '',
  },
] as const

/** 首次使用的分支、远端目录和 S3 客户端标识；服务端对旧配置缺字段使用同一默认值。 */
const defaults = { branch: 'main', path: 'beidanci', userAgent: 'rclone/v1.6' }

/** 移动端进程可能被系统直接回收，恢复前台时再补传未完成的同步。 */
const switches = isMobile ? [
  { key: 'startup', label: '启动时同步', hint: '打开应用并进入首页后自动同步。' },
  { key: 'show', label: '返回前台时同步', hint: '回到拾词时检查其他设备的学习进度。' },
  { key: 'hide', label: '进入后台时同步', hint: '先保存本机进度，再尝试同步。' },
] as const : [
  { key: 'startup', label: '启动时同步', hint: '打开应用并进入首页后自动同步。' },
  { key: 'show', label: '显示窗口时同步', hint: '重新打开隐藏的窗口时自动同步。' },
  { key: 'hide', label: '收起时同步', hint: isLinux ? '用快捷键或 beidanci --toggle 隐藏窗口后自动同步。' : '窗口收起到托盘后自动同步。' },
  { key: 'exit', label: '退出前同步', hint: '退出应用前先同步，失败时可重试或直接退出。' },
] as const

/** 将旧 GitHub 配置投影为 Git 草稿；仅用于回显，保存成功前不改变原有同步方式。 */
function projectConfig(config: Config): Config {
  if (config.kind !== 'github') return { ...config }
  return { ...config, kind: 'git', endpoint: `https://github.com/${config.repo}.git`, repo: '' }
}

/** 逐字段比较配置，避免把状态刷新产生的新对象误当成用户修改。 */
function sameConfig(left: Config, right: Config) {
  return (Object.keys(right) as (keyof Config)[]).every(key => left[key] === right[key])
}

/** 主线程已保存配置在设置页中的投影，旧 GitHub 连接显示为 Git 草稿。 */
const savedConfig = computed(() => projectConfig(props.state.config))
/** 编辑中的配置副本，保存或测试时提交给主线程。 */
const draft = ref<Config>(projectConfig(props.state.config))
/** 连接验证通过并保存后清空，校验失败时保留输入供用户修正。 */
const secret = ref('')
/** Git 认证数据只随本次请求提交，账号不参与计算历史仓库的同步目标标识。 */
const gitAccount = ref('')
/** SSH 私钥和主机指纹在切换服务时一并清空。 */
const privateKey = ref('')
/** 可信主机公钥的 SHA256 指纹，与用户的登录公钥无关。 */
const fingerprint = ref('')
/** 两种 SSH 克隆地址共用相同的凭据表单。 */
const ssh = computed(() => /^(ssh:\/\/|[^:/\s]+@)/i.test(draft.value.endpoint.trim()))

/** 配置刷新或切换目标时丢弃临时凭据，防止带到其他服务器。 */
function clearCredentials() {
  secret.value = ''
  gitAccount.value = ''
  privateKey.value = ''
  fingerprint.value = ''
}
/** 提交保存期间允许离开，保存失败后仍留在表单的用户可以继续修改。 */
const saving = ref(false)
/** 配置或临时凭据仍有修改时提示，用户撤回输入后自动恢复为未修改。 */
const hasUnsavedChanges = computed(() => !saving.value && (
  !sameConfig(draft.value, savedConfig.value) ||
  [secret.value, gitAccount.value, privateKey.value, fingerprint.value].some(Boolean)
))
defineExpose({ hasUnsavedChanges })
/** 当前服务类型的入口文案和凭据提示。 */
const provider = computed(() => providers.find(item => item.kind === draft.value.kind) ?? providers[0])
/** 只有与已保存服务完全相同的目标才可沿用密钥。 */
const usesSavedSecret = computed(() => props.state.hasSecret &&
  (['kind', 'endpoint', 'username', 'region', 'bucket', 'repo', 'branch', 'path'] as const)
    .every(key => draft.value[key] === savedConfig.value[key]))
/** 是否已配置过同步服务。 */
const configured = computed(() => props.state.configured)
/** 等待确认的恢复版本。 */
const pendingRestore = ref<{ id: string, at: number } | null>(null)
/** 等待确认的断开操作。 */
const confirmingDisconnect = ref(false)
/** 原生确认弹窗负责遮罩和键盘焦点。 */
const confirmDialog = ref<HTMLDialogElement>()
// 切换服务时清空上一个服务的凭据，避免把密钥发给另一家服务。
watch(() => draft.value.kind, kind => {
  clearCredentials()
  const saved = savedConfig.value
  const { startup, show, hide, exit } = draft.value
  draft.value = kind === saved.kind ? { ...saved, startup, show, hide, exit } : {
    kind, endpoint: '', username: '', region: 'us-east-1', bucket: '', repo: '', ...defaults, startup, show, hide, exit,
  }
})
watch(() => draft.value.endpoint, () => {
  if (isAndroid && draft.value.kind === 'git') clearCredentials()
})
watch(() => props.state, (state, previous) => {
  // 配置回读可能发生在页面重新挂载之后，普通状态更新则要保留草稿。
  if (state.configRevision === previous.configRevision && state.configured === previous.configured &&
    sameConfig(state.config, previous.config)) return
  draft.value = projectConfig(state.config)
  clearCredentials()
})
watch(() => props.busy, busy => {
  if (!busy) saving.value = false
})

onBeforeUnmount(() => {
  clearCredentials()
  confirmDialog.value?.close()
})

/** 去掉连接字段的首尾空白，密码按原始输入交给凭据管理器。 */
function submittedConfig(): { config: Config, secret: string } {
  const config: Config = {
    ...draft.value,
    endpoint: draft.value.endpoint.trim(),
    username: draft.value.username.trim(),
    region: draft.value.region.trim(),
    bucket: draft.value.bucket.trim(),
    userAgent: draft.value.userAgent.trim(),
    repo: draft.value.repo.trim(),
    branch: draft.value.branch.trim() || defaults.branch,
    path: draft.value.path.trim() || defaults.path,
  }
  if (isAndroid && config.kind === 'git') {
    const auth = ssh.value
      ? { privateKey: privateKey.value, passphrase: secret.value, fingerprint: fingerprint.value.trim() }
      : { username: gitAccount.value.trim(), token: secret.value }
    return { config, secret: Object.values(auth).some(Boolean) ? JSON.stringify(auth) : '' }
  }
  return { config, secret: secret.value }
}

/** 保存后由状态回读确认服务验证已经成功。 */
function save() {
  if (props.busy) return
  const payload = submittedConfig()
  saving.value = true
  emit('save', payload.config, payload.secret)
}

/** 测试当前草稿连接，不改变已保存配置。 */
function test() {
  if (props.busy) return
  const payload = submittedConfig()
  emit('test', payload.config, payload.secret)
}

/** 立即同步。 */
function syncNow() {
  if (props.busy) return
  emit('sync')
}

/** 打开原生确认弹窗。 */
async function openConfirm() {
  await nextTick()
  confirmDialog.value?.showModal()
}

/** 询问是否恢复到指定版本。 */
function askRestore(item: { id: string, at: number }) {
  if (props.busy) return
  pendingRestore.value = item
  confirmingDisconnect.value = false
  void openConfirm()
}

/** 询问是否断开同步服务。 */
function askDisconnect() {
  if (props.busy) return
  pendingRestore.value = null
  confirmingDisconnect.value = true
  void openConfirm()
}

/** 取消确认，保留当前数据与配置。 */
function cancelConfirm() {
  if (props.busy) return
  confirmDialog.value?.close()
  pendingRestore.value = null
  confirmingDisconnect.value = false
}

/** 仅在用户确认后发出恢复或断开操作。 */
function confirm() {
  if (props.busy) return
  const restoreId = pendingRestore.value?.id
  const disconnecting = confirmingDisconnect.value
  confirmDialog.value?.close()
  pendingRestore.value = null
  confirmingDisconnect.value = false
  if (restoreId) emit('restore', restoreId)
  else if (disconnecting) emit('disconnect')
}

/** 格式化时间，缺失历史时间戳时使用可读占位。 */
function formatTime(at: number): string {
  if (!Number.isFinite(at) || at <= 0) return '时间未知'
  return new Date(at).toLocaleString('zh-CN', {
    year: 'numeric', month: '2-digit', day: '2-digit', hour: '2-digit', minute: '2-digit',
  })
}

/** 最近同步时间的可读文本。 */
const lastSyncText = computed(() => props.state.lastSync === null ? '尚未同步' : formatTime(props.state.lastSync))
</script>

<template>
  <div class="sync-settings">
    <section class="sync-overview" aria-label="同步状态">
      <p>在其他设备上选择相同的服务和目录，即可接着学习。离线时进度会保存在本机。</p>
      <dl class="status-grid">
        <div>
          <dt>同步状态</dt>
          <dd><span class="status-dot" :class="{ on: configured }" aria-hidden="true"></span>{{ busy ? '处理中' : failed ? '操作失败' : configured ? '已配置' : '尚未配置' }}</dd>
        </div>
        <div>
          <dt>待同步变更</dt>
          <dd>{{ state.pending }} 条</dd>
        </div>
        <div>
          <dt>最近同步</dt>
          <dd>{{ lastSyncText }}</dd>
        </div>
      </dl>
    </section>

    <form @submit.prevent="save">
    <fieldset class="sync-form" :disabled="busy">
      <legend>同步服务</legend>
      <div class="provider-grid" role="radiogroup" aria-label="同步服务类型">
        <label v-for="item in providers" :key="item.kind" class="provider-option" :class="{ selected: draft.kind === item.kind }">
          <input v-model="draft.kind" type="radio" name="sync-provider" :value="item.kind" />
          <component :is="item.icon" :size="18" aria-hidden="true" />
          <span>{{ item.label }}</span>
        </label>
      </div>
      <p class="provider-hint"><component :is="provider.icon" :size="15" aria-hidden="true" />{{ provider.hint }}</p>
      <p v-if="!isAndroid && state.config.kind === 'github' && draft.kind === 'git'" class="provider-hint">
        已填入原 GitHub 仓库地址。配置好系统 Git 凭据后，点击「保存并同步」完成切换。
      </p>

      <div class="field-grid">
        <label class="field wide">
          <span>{{ draft.kind === 'git' ? '仓库地址' : '服务地址' }}</span>
          <input v-model="draft.endpoint" :type="draft.kind === 'git' ? 'text' : 'url'" inputmode="url" spellcheck="false" autocomplete="off"
            :placeholder="draft.kind === 'webdav' ? 'https://dav.example.com/remote.php/dav/files/your-name' : draft.kind === 's3' ? 'https://s3.example.com' : 'https://host/owner/repo.git'" />
          <small v-if="draft.kind === 'git'" class="field-hint">支持 HTTPS、ssh:// 或 git@host:path 克隆地址。</small>
          <small v-else-if="/^http:\/\//i.test(draft.endpoint.trim())" class="sync-error">
            HTTP 会明文传输学习数据{{ draft.kind === 'webdav' ? '和 WebDAV 密码' : '' }}，建议使用 HTTPS。
          </small>
        </label>
        <label v-if="draft.kind === 'webdav' || draft.kind === 's3'" class="field">
          <span>{{ draft.kind === 's3' ? 'Access Key ID' : 'WebDAV 用户名' }}</span>
          <input v-model="draft.username" type="text" spellcheck="false" autocomplete="off"
            :placeholder="draft.kind === 's3' ? 'AKIA…' : '用户名'" />
        </label>
        <label v-if="draft.kind !== 'git'" class="field">
          <span>{{ provider.secretLabel }}</span>
          <input v-model="secret" type="password" autocomplete="new-password" maxlength="4096" spellcheck="false"
            :placeholder="usesSavedSecret ? '已保存密钥，留空继续沿用' : provider.secretHint" />
        </label>
        <template v-if="isAndroid && draft.kind === 'git'">
          <template v-if="ssh">
            <label class="field wide">
              <span>SSH 私钥</span>
              <textarea v-model="privateKey" rows="4" autocomplete="off" autocapitalize="off" spellcheck="false"
                placeholder="粘贴完整私钥，包含首尾标记" />
            </label>
            <label class="field wide">
              <span>服务器主机指纹</span>
              <input v-model="fingerprint" autocomplete="off" spellcheck="false" placeholder="SHA256:…" />
              <small class="field-hint">请从 Git 服务商或服务器管理员处核对主机公钥指纹。</small>
            </label>
          </template>
          <label v-else class="field">
            <span>Git 用户名</span>
            <input v-model="gitAccount" autocomplete="off" spellcheck="false" autocapitalize="off" />
          </label>
          <label class="field">
            <span>{{ ssh ? '私钥口令（可选）' : '访问令牌' }}</span>
            <input v-model="secret" type="password" autocomplete="off" spellcheck="false" />
          </label>
          <small v-if="usesSavedSecret" class="field wide">认证信息全部留空可沿用已保存的凭据。</small>
        </template>
        <label v-if="draft.kind === 's3'" class="field">
          <span>区域（Region）</span>
          <input v-model="draft.region" type="text" spellcheck="false" autocomplete="off" placeholder="例如 us-east-1 或 auto" />
        </label>
        <label v-if="draft.kind === 's3'" class="field">
          <span>存储桶（Bucket）</span>
          <input v-model="draft.bucket" type="text" spellcheck="false" autocomplete="off" placeholder="存储桶名称" />
        </label>
        <label v-if="draft.kind === 's3'" class="field">
          <span>User-Agent</span>
          <input v-model="draft.userAgent" type="text" spellcheck="false" autocomplete="off" maxlength="512" placeholder="例如 rclone/v1.6 或 S3Drive" />
          <small class="field-hint">默认 rclone/v1.6，可按服务要求修改；清空后不主动发送。部分服务按创建密钥时选择的客户端校验此值。</small>
        </label>
        <label v-if="draft.kind === 'git'" class="field">
          <span>分支</span>
          <input v-model="draft.branch" type="text" spellcheck="false" autocomplete="off" :placeholder="defaults.branch" />
        </label>
        <label class="field" :class="{ wide: draft.kind !== 'git' }">
          <span>同步目录</span>
          <input v-model="draft.path" type="text" spellcheck="false" autocomplete="off" :placeholder="defaults.path" />
        </label>
      </div>
      <p v-if="isAndroid" class="secret-note">凭据经 Android 密钥库保护，仅保存在本机。</p>
      <p v-else class="secret-note"><AlertCircle :size="15" aria-hidden="true" />{{ draft.kind === 'git'
        ? '需要本机安装 Git。HTTPS 使用已保存的系统 Git 凭据。SSH 使用本机密钥，需事先信任主机。测试连接只读。'
        : isLinux ? '密钥保存在系统密钥环（Secret Service）中。' : '密钥保存在 Windows 凭据管理器中。' }}</p>

      <div class="switch-group">
        <div class="switch-head">
          <h3>自动同步时机</h3>
          <small>关闭后仍可手动同步。</small>
        </div>
        <label v-for="item in switches" :key="item.key" class="switch-row">
          <span class="switch-copy">
            <b>{{ item.label }}</b>
            <small>{{ item.hint }}</small>
          </span>
          <span class="switch-control">
            <input v-model="draft[item.key]" type="checkbox" role="switch" />
          </span>
        </label>
      </div>

      <div class="actions">
        <button type="submit" class="primary" :disabled="busy"><Save :size="16" aria-hidden="true" />{{ busy ? '正在处理…' : '保存并同步' }}</button>
        <button type="button" class="secondary" :disabled="busy" @click="test"><Radio :size="16" aria-hidden="true" />测试连接</button>
        <button v-if="configured" type="button" class="secondary" :disabled="busy" @click="syncNow"><RotateCcw :size="16" aria-hidden="true" />立即同步</button>
        <button v-if="configured" type="button" class="secondary delete-action" :disabled="busy" @click="askDisconnect"><Unlink :size="16" aria-hidden="true" />断开同步</button>
      </div>
    </fieldset>
    </form>

    <p v-if="message" class="feedback" :class="{ error: failed }" :role="failed ? 'alert' : 'status'">{{ message }}</p>

    <section v-if="configured" class="history" aria-labelledby="sync-history-title">
      <div class="history-head">
        <h3 id="sync-history-title"><History :size="16" aria-hidden="true" />本机恢复点</h3>
        <small>最近 6 份，仅保存在本机</small>
      </div>
      <p v-if="!history.length" class="history-empty">暂无可恢复的历史版本。首次覆盖或合并前，拾词会自动在本机保存恢复点。</p>
      <ul v-else class="history-list">
        <li v-for="item in history" :key="item.id">
          <span><b>{{ formatTime(item.at) }}</b><small>版本 {{ item.id.slice(0, 8) }}</small></span>
          <button class="secondary" type="button" :disabled="busy" @click="askRestore(item)"><RotateCcw :size="15" aria-hidden="true" />恢复到此版本</button>
        </li>
      </ul>
    </section>

    <dialog ref="confirmDialog" class="app-dialog sync-dialog" aria-labelledby="sync-confirm-title" @cancel.prevent="cancelConfirm">
      <form @submit.prevent="confirm">
        <h2 id="sync-confirm-title">{{ pendingRestore ? '恢复历史版本' : '断开同步服务' }}</h2>
        <p v-if="pendingRestore">确定恢复到 {{ formatTime(pendingRestore.at) }} 的版本？这会替换本机和云端的学习数据。操作前会自动保存恢复点。</p>
        <p v-else-if="!isAndroid && state.config.kind === 'git'">断开后会停止同步。重新连接同一仓库、分支和目录后，可以使用本机恢复点。</p>
        <p v-else>断开后会移除拾词保存的凭据并停止同步。重新连接同一目标后，可以使用本机恢复点。</p>
        <div class="dialog-actions">
          <button class="secondary" type="button" :disabled="busy" autofocus @click="cancelConfirm">取消</button>
          <button class="secondary" type="submit" :class="{ 'delete-action': !pendingRestore }" :disabled="busy">{{ pendingRestore ? '确认恢复' : '确认断开' }}</button>
        </div>
      </form>
    </dialog>
  </div>
</template>

<style scoped>
.sync-settings, .sync-form, .sync-overview, .history, .sync-dialog form {
  display: grid;
  min-width: 0;
  gap: 16px;
}
.sync-settings { max-width: 720px; container-type: inline-size; }
.sync-form, .sync-overview, .history {
  margin: 0;
  padding: 20px;
  border: 1px solid var(--line);
  border-radius: 14px;
  background: var(--paper);
}
.sync-form legend, h3 { margin: 0; font-size: 15px; font-weight: 600; }
.sync-form legend { padding: 0 6px; }
p { color: var(--muted); font-size: 14px; line-height: 1.65; overflow-wrap: anywhere; }
.status-grid, .provider-grid, .field-grid {
  display: grid;
  grid-template-columns: repeat(3, minmax(0, 1fr));
  gap: 10px;
  margin: 0;
}
.status-grid { grid-template-columns: 1fr 1fr 1.6fr; }
.status-grid dt { color: var(--muted); font-size: 13px; }
.status-grid dd { margin: 5px 0 0; font-weight: 600; font-size: 14px; }
.status-dot { display: inline-block; width: 8px; height: 8px; margin-right: 6px; border-radius: 50%; background: var(--muted); }
.status-dot.on { background: var(--accent); }
.provider-option, .provider-hint, .secret-note, .actions, h3, .dialog-actions {
  display: flex;
  align-items: center;
  gap: 8px;
}
.provider-option {
  position: relative;
  justify-content: center;
  min-height: 42px;
  font-size: 14px;
  border: 1px solid var(--line);
  border-radius: 10px;
}
.provider-option input { position: absolute; inset: 0; opacity: 0; cursor: pointer; }
.provider-option.selected { color: var(--accent); background: var(--soft); border-color: var(--accent); }
.provider-option:has(input:focus-visible) { outline: 2px solid var(--accent); outline-offset: 2px; }
.field-grid { grid-template-columns: repeat(2, minmax(0, 1fr)); gap: 16px; }
.field { display: grid; gap: 6px; min-width: 0; font-size: 14px; font-weight: 600; }
.field.wide { grid-column: 1 / -1; }
.field input, .field textarea {
  width: 100%;
  min-height: 40px;
  border: 1px solid var(--line);
  border-radius: 8px;
  padding: 8px 10px;
  background: var(--paper);
  font-weight: 400;
}
.secret-note { font-size: 13px; }
.field textarea { color: inherit; font: inherit; resize: vertical; -webkit-text-security: disc; }
.switch-head, .history-head, .switch-row, .history-list li {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
}
.switch-head, .history-head { flex-wrap: wrap; }
.switch-row, .history-list li { padding: 12px 0; border-bottom: 1px solid var(--line); }
.switch-row { font-size: 14px; cursor: pointer; }
.switch-copy, .history-list li > span { display: grid; gap: 3px; }
.switch-control input {
  display: block;
  appearance: none;
  cursor: pointer;
  width: 38px;
  margin: 0;
  padding: 3px;
  background: var(--muted);
  border-radius: 20px;
}
.switch-control input::after {
  content: '';
  display: block;
  width: 16px;
  height: 16px;
  border-radius: 50%;
  background: var(--paper);
  transition: transform .15s;
}
.switch-control input:checked { background: var(--accent); }
.switch-control input:checked::after { transform: translateX(16px); }
.actions, .dialog-actions, .history-list li { flex-wrap: wrap; }
.dialog-actions { justify-content: flex-end; }
.feedback { padding: 10px 14px; border-radius: 10px; background: var(--soft); color: var(--accent); }
.sync-error, .feedback.error { color: var(--error); background: var(--error-bg); }
.history-list { margin: 0; padding: 0; font-size: 14px; }
.sync-dialog { width: min(400px, 90%); padding: 24px; }
@container (max-width: 490px) {
  .field-grid, .provider-grid { grid-template-columns: minmax(0, 1fr); }
  .status-grid { grid-template-columns: repeat(2, minmax(0, 1fr)); }
  .status-grid > div:last-child { grid-column: 1 / -1; }
  .sync-form, .sync-overview, .history { padding: 14px; }
  .actions > button { flex: 1 1 130px; }
}
</style>
