import react from "@vitejs/plugin-react";
import { defineConfig } from "vitest/config";

const bridge = `127.0.0.1:${process.env.POSTERN_PORT ?? 14210}`;

export default defineConfig(({ command }) => ({
  plugins: [react()],
  // For the development bridge only. A build never contains one.
  define: { __BRIDGE_TOKEN__: JSON.stringify(command === "serve" ? (process.env.POSTERN_TOKEN ?? "") : "") },
  clearScreen: false,
  cacheDir: process.env.VITE_CACHE || undefined,
  server: {
    host: "127.0.0.1",
    port: Number(process.env.VITE_PORT ?? 1420),
    strictPort: true,
    watch: { ignored: ["**/src-tauri/**", "**/target/**", "**/crates/**", "**/docs/**"] },
    proxy: { "/bridge": { target: `http://${bridge}`, ws: true, rewrite: (path) => path.replace(/^\/bridge/, "") } },
  },
  build: { target: ["es2022", "safari15"], chunkSizeWarningLimit: 1500 },
  test: { include: ["src/**/*.test.ts"] },
}));
