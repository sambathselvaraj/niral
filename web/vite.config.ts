import react from "@vitejs/plugin-react";
import { defineConfig } from "vitest/config";

export default defineConfig({
  plugins: [react()],
  server: {
    // Set REPORTER_PUBLIC_URL to http://localhost:5173 while developing.
    port: 5173,
    strictPort: true,
    proxy: { "/api": "http://127.0.0.1:8080" },
    // The bundled fonts live outside this folder.
    fs: { allow: [".", "../assets"] },
  },
  build: { target: "es2023", chunkSizeWarningLimit: 900 },
  test: { environment: "happy-dom" },
});
