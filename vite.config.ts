import { defineConfig } from 'vitest/config'
import vue from '@vitejs/plugin-vue'

export default defineConfig({
  plugins: [vue()],
  server: { watch: { ignored: ['**/src-tauri/**', '**/.audit/**'] } },
  test: { include: ['src/**/*.test.ts', 'src/**/*.spec.ts'] }
})
