import { sveltekit } from '@sveltejs/kit/vite';
import { defineConfig } from 'vite';
import tailwindcss from '@tailwindcss/vite';
import { existsSync } from 'node:fs';
import { fileURLToPath } from 'node:url';

export default defineConfig({
  plugins: [
    tailwindcss(),
    sveltekit(),
    {
      name: 'workbench-dev-cli',
      configureServer() {
        const binary = process.platform === 'win32' ? 'n8n-rust.exe' : 'n8n-rust';
        const localCli = fileURLToPath(new URL(`../../target/debug/${binary}`, import.meta.url));
        if (!process.env.N8N_RUST_BIN && existsSync(localCli)) process.env.N8N_RUST_BIN = localCli;
      },
    },
  ],
  server: { host: '127.0.0.1' },
});
