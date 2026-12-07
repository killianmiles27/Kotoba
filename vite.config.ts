import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";
import tailwindcss from "@tailwindcss/vite";

// Tauri dev server contract: fixed port 1420, strict so HMR never drifts.
const host = process.env.TAURI_DEV_HOST;

export default defineConfig({
  plugins: [react(), tailwindcss()],
  resolve: {
    dedupe: ["react", "react-dom"],
  },
  optimizeDeps: {
    // Only the app shell is pre-bundled. Heavy feature libs (Excalidraw,
    // Recharts, TipTap/Yjs) stay out of the cold-start graph and load via
    // their lazy manualChunks on first use.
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
    rollupOptions: {
      output: {
        // Split heavy vendor libraries into their own chunks so the initial
        // cold start only downloads the app shell and each heavy feature
        // (whiteboard, docs, charts, diagrams, motion, math) loads on demand.
        manualChunks(id) {
          // Anchor shared startup modules so a lazy feature's vendor chunk
          // cannot pull them in and become an entry dependency.
          if (
            id.includes("vite/preload-helper") ||
            id.includes("node_modules/react/") ||
            id.includes("node_modules/react-dom/") ||
            id.includes("node_modules/scheduler/")
          ) return "vendor-react";
          if (id.includes("@excalidraw")) return "vendor-excalidraw";
          if (id.includes("mermaid")) return "vendor-mermaid";
          if (id.includes("recharts")) return "vendor-recharts";
          if (id.includes("@tiptap")) return "vendor-tiptap";
          if (id.includes("framer-motion")) return "vendor-framer-motion";
          if (id.includes("katex")) return "vendor-katex";
          return undefined;
        },
      },
    },
  },
});
