/// <reference types="vitest/config" />
import react from '@vitejs/plugin-react';
import { defineConfig } from 'vite';

// Tauri serves the dev build on a fixed port and handles its own console.
// `--mode web` builds the browser version (mocky-mail-server serves it) into
// dist-web, and `npm run dev:web` passes the API to a server on port 8080.
export default defineConfig(({ mode }) => {
  const web = mode === 'web';
  const server = 'http://localhost:8080';
  return {
    plugins: [react()],
    clearScreen: false,
    server: web
      ? {
          port: 1421,
          strictPort: true,
          proxy: { '/api': { target: server, ws: true }, '/oauth': server },
        }
      : { port: 1420, strictPort: true },
    envPrefix: ['VITE_', 'TAURI_ENV_'],
    define: web ? { 'import.meta.env.VITE_MOCKY_TARGET': JSON.stringify('web') } : {},
    build: { target: 'es2022', sourcemap: true, outDir: web ? 'dist-web' : 'dist' },
    test: {
      environment: 'jsdom',
      globals: true,
      setupFiles: ['./src/test/setup.ts'],
      css: false,
      restoreMocks: true,
    },
  };
});
