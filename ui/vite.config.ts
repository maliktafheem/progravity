/// <reference types="vitest/config" />
import { defineConfig } from 'vite';
import react from '@vitejs/plugin-react';
import tailwindcss from '@tailwindcss/vite';

// The exe embeds ui/dist (no devUrl: see docs/development.md). `npm run dev` serves the UI with a mock core.
export default defineConfig({
  plugins: [react(), tailwindcss()],
  clearScreen: false,
  server: { port: 5173, strictPort: true },
  build: { outDir: 'dist', emptyOutDir: true, target: 'es2022', license: { fileName: '.vite/licenses.json' } },
  test: { include: ['src/**/*.test.ts', 'src/**/*.test.tsx'] },
});
