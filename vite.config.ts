import react from "@vitejs/plugin-react";
import { defineConfig } from "vitest/config";

const bridge = `127.0.0.1:${process.env.POSTERN_PORT ?? 14210}`;

export default defineConfig({
  plugins: [react()],
  clearScreen: false,
  server: {
    host: "127.0.0.1",
    port: Number(process.env.VITE_PORT ?? 1420),
    strictPort: true,
    watch: { ignored: ["**/src-tauri/**", "**/target/**", "**/crates/**", "**/docs/**"] },
    proxy: { "/bridge": { target: `http://${bridge}`, ws: true, rewrite: (path) => path.replace(/^\/bridge/, "") } },
  },
  build: { target: ["es2022", "safari15"], chunkSizeWarningLimit: 1500 },
  test: { include: ["src/**/*.test.ts"] },
});
