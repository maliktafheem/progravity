/// <reference types="vitest/config" />
import { defineConfig } from 'vite';
import react from '@vitejs/plugin-react';
import tailwindcss from '@tailwindcss/vite';

// The exe embeds ui/dist (no devUrl). `npm run dev` serves the UI with a mock core.
export default defineConfig({
  plugins: [react(), tailwindcss()],
  clearScreen: false,
  server: { port: 5173, strictPort: true },
  build: { outDir: 'dist', emptyOutDir: true, target: 'es2022', license: { fileName: '.vite/licenses.json' } },
  // Some tests open whole screens; a busy or slow computer needs more than the default 5 s for them.
  test: { testTimeout: 20_000, setupFiles: ['src/testing/strict.ts'], include: ['src/**/*.test.ts', 'src/**/*.test.tsx'] },
});
