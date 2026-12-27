import { defineConfig } from 'vitest/config'
import vue from '@vitejs/plugin-vue'
import { existsSync } from 'node:fs'
import { bookPlugin } from './scripts/books'

export default defineConfig(({ mode }) => {
  // 正式构建仅在明确选择完整版时读压缩包，精简版与测试无需第三方数据。
  const full = process.env.BEIDANCI_EDITION === 'full' ||
    (mode === 'development' && !process.env.BEIDANCI_EDITION && existsSync('reference/dict-master.zip'))
  return {
    // 仅向页面暴露平台名称，避免将构建环境中的其他变量打入应用。
    envPrefix: ['VITE_', 'TAURI_ENV_PLATFORM'],
    plugins: [vue(), full && bookPlugin()],
    define: full ? {} : { __BUILTIN_BOOKS__: '[]' },
    server: { watch: { ignored: ['**/src-tauri/**', '**/.audit/**'] } },
    test: { include: ['src/**/*.test.ts', 'src/**/*.spec.ts'] }
  }
})
