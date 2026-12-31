import react from "@vitejs/plugin-react";
import { defineConfig } from "vitest/config";

export default defineConfig({
  plugins: [react()],
  server: {
    // Set REPORTER_PUBLIC_URL to http://localhost:5173 while developing.
    port: 5173,
    strictPort: true,
    // Signing in AI tools begins at /oauth/authorize, which is a page of this app.
    proxy: Object.fromEntries(
      ["/api", "/mcp", "/.well-known", "/oauth/register", "/oauth/token", "/oauth/revoke"].map((path) => [
        path,
        "http://127.0.0.1:8080",
      ]),
    ),
    // The bundled fonts and the user guide live outside this folder.
    fs: { allow: [".", "../assets", "../docs"] },
  },
  build: {
    target: "es2023",
    chunkSizeWarningLimit: 900,
    license: { fileName: "licenses.md" },
    // The app, and the page that other websites show in a frame.
    rolldownOptions: { input: ["index.html", "embed.html"] },
  },
  test: { environment: "happy-dom" },
});
