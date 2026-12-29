import { fileURLToPath } from "node:url";
import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";
import tailwindcss from "@tailwindcss/vite";

// The UI is embedded in the binary and served under /workspace
// (plan 04). In dev, Vite proxies API calls to a local `fmcp serve`.
export default defineConfig({
  base: "/workspace/",
  plugins: [react(), tailwindcss()],
  resolve: {
    alias: {
      "@": fileURLToPath(new URL("./src", import.meta.url)),
    },
  },
  server: {
    proxy: {
      "/api": "http://127.0.0.1:8080",
      "/health": "http://127.0.0.1:8080",
      "/mcp": "http://127.0.0.1:8080",
    },
  },
});
