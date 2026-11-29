import { defineConfig } from "vite";

export default defineConfig({
  ssr: { noExternal: true },
  build: { ssr: "src/worker-module.ts", outDir: "out/vite-ssr-module" },
});
