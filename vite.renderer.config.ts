import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { defineConfig } from 'vite';
import react from '@vitejs/plugin-react';

const root = path.dirname(fileURLToPath(import.meta.url));
const version = JSON.parse(fs.readFileSync(path.join(root, 'package.json'), 'utf8')).version;

// The renderer is built straight into src-tauri/dist, which tauri.conf.json
// names as the frontend the host embeds.
export default defineConfig({
  configFile: false,
  plugins: [react()],
  envDir: false,
  define: { __SPALEVOICE_RELEASE__: JSON.stringify('spalevoice@' + version) },
  root: path.join(root, 'src/renderer'),
  base: './',
  build: { outDir: path.join(root, 'src-tauri/dist'), emptyOutDir: true, sourcemap: false },
  resolve: { alias: { '@shared': path.join(root, 'src/shared') } },
  server: { port: 5190, strictPort: false },
});
