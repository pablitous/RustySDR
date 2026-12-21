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
  build: { outDir: 'dist', emptyOutDir: true },
});
