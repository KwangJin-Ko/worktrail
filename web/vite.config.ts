import { defineConfig } from 'vitest/config';
import type { Plugin } from 'vite';
import { svelte } from '@sveltejs/vite-plugin-svelte';

// API target for the dev proxy. Override with WORKTRAIL_API=http://host:port
const apiTarget = process.env.WORKTRAIL_API ?? 'http://127.0.0.1:8787';
// WORKTRAIL_MOCK=1 serves an in-memory mock of docs/api-v1.md instead of proxying (dev and preview).
const useMock = process.env.WORKTRAIL_MOCK === '1';

function mockApi(): Plugin {
  return {
    name: 'workspace-mock-api',
    async configureServer(server) {
      const { createMockHandler } = await import('./mock/server.mjs');
      server.middlewares.use(createMockHandler());
    },
    async configurePreviewServer(server) {
      const { createMockHandler } = await import('./mock/server.mjs');
      server.middlewares.use(createMockHandler());
    },
  };
}

export default defineConfig({
  plugins: [svelte(), ...(useMock ? [mockApi()] : [])],
  server: {
    port: 5173,
    proxy: useMock ? undefined : { '/api': { target: apiTarget, changeOrigin: false } },
  },
  preview: {
    port: 4173,
    proxy: useMock ? undefined : { '/api': { target: apiTarget, changeOrigin: false } },
  },
  build: {
    outDir: 'dist',
    emptyOutDir: true,
    target: 'es2022',
    sourcemap: false,
    // Heavy views are dynamic imports, so they become their own hashed chunks.
    chunkSizeWarningLimit: 700,
  },
  test: {
    include: ['src/**/*.test.ts'],
    environment: 'node',
  },
});
