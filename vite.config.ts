import tailwindcss from '@tailwindcss/vite';
import react from '@vitejs/plugin-react';
import { defineConfig } from 'vite';

import { pdfjsData } from './scripts/pdfjs-data.ts';

// Tauri serves the dev frontend over a fixed port and watches the Rust crate
// out of band, so the Vite dev server is pinned and told not to watch
// `src-tauri/`. `TAURI_DEV_HOST` is exported by the Tauri CLI when developing
// against a physical device on the LAN; honour it for HMR when present.
const host = process.env.TAURI_DEV_HOST;

export default defineConfig(async () => ({
  plugins: [react(), tailwindcss(), pdfjsData()],

  build: {
    // Emit every asset — fonts especially — as a hashed file under /assets, never
    // an inlined `data:` URL. The renderer CSP is `font-src 'self'`, which does
    // NOT cover `data:`; an inlined @font-face would be silently blocked and that
    // weight would fail to load. Forcing files keeps every face same-origin.
    assetsInlineLimit: 0,
  },

  // Prevent Vite from clearing Rust compiler output in the shared terminal.
  clearScreen: false,
  server: {
    port: 1420,
    strictPort: true,
    host: host || false,
    hmr: host
      ? {
          protocol: 'ws',
          host,
          port: 1421,
        }
      : undefined,
    watch: {
      ignored: ['**/src-tauri/**'],
    },
  },
}));
