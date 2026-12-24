import { defineConfig } from "vite";

export default defineConfig({
  ssr: { noExternal: true },
  build: { ssr: "src/server.ts", outDir: "out/vite", emptyOutDir: true },
});
