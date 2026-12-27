import { defineConfig } from "vite";

// FastAPI mounts dist/ under `/companion/`, so emit relative URLs.
// Dev server proxies /v1/* to the local sidecar (defaults to :8080). A plain
// string target replaces the Host header, and the sidecar then refuses each
// POST as cross-origin.
export default defineConfig({
  base: "./",
  build: {
    target: "es2022",
    outDir: "dist",
    emptyOutDir: true,
  },
  server: {
    port: 5174,
    proxy: {
      "/v1": { target: "http://localhost:8080", changeOrigin: false },
    },
  },
});
