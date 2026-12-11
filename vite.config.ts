import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";
import tailwindcss from "@tailwindcss/vite";
import pkg from "./package.json" with { type: "json" };

// Tauri dev server contract: fixed port 1420, strict so HMR never drifts.
const host = process.env.TAURI_DEV_HOST;

export default defineConfig({
  // Real app version from package.json (single source of truth) — never
  // hardcode a version string in source; Settings shows v1.0.0, not v0.1.0.
  define: {
    __APP_VERSION__: JSON.stringify(pkg.version),
  },
  plugins: [react(), tailwindcss()],
  resolve: {
    dedupe: ["react", "react-dom"],
  },
  optimizeDeps: {
    // Pre-bundle the app shell in development. Studio dependencies load
    // through their lazy entry points.
    include: ["react", "react-dom", "framer-motion"],
  },
  clearScreen: false,
  server: {
    port: 1420,
    strictPort: true,
    host: host || false,
    hmr: host ? { protocol: "ws", host, port: 1421 } : undefined,
    watch: { ignored: ["**/src-tauri/**", "**/.qa", "**/.qa/**"] },
  },
  build: {
    sourcemap: false,
  },
});
