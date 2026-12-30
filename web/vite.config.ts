import { defineConfig } from 'vite';
import react from '@vitejs/plugin-react';

// En desarrollo (`npm run dev`) la API y los WebSocket se redirigen al servidor RustySDR en el 8073.
export default defineConfig({
  plugins: [react()],
  server: {
    proxy: {
      '/api': { target: 'http://localhost:8073', ws: true },
      '/ws/': { target: 'ws://localhost:8073', ws: true },
    },
  },
  // La app de Mac usa el Safari del sistema: el 15.4 es el de macOS Monterey 12.3.
  // Si cambia, actualizar «Sistemas compatibles» en los dos README, `site/en.mjs`, `site/es.mjs` y `minimumSystemVersion` en tauri.conf.json.
  build: { outDir: 'dist', emptyOutDir: true, target: ['safari15.4', 'chrome111', 'firefox114'] },
});
