import { defineConfig } from 'vite';
import react from '@vitejs/plugin-react';
import tailwindcss from '@tailwindcss/vite';

// 使用相对路径 `base: './'`，确保同一份 `dist/` 既能挂在 Daemon 的 `/ui/` 下，
// 也能独立部署在任意静态托管网站的根目录或子目录。
export default defineConfig({
  base: './',
  plugins: [react(), tailwindcss()],
  server: {
    port: 5173,
  },
});
