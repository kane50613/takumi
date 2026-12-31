import { defineConfig, type UserConfig } from "tsdown";
import { wasmInstance } from "../scripts/wasm-instance";

const config: UserConfig = defineConfig({
  copy: ["../scripts/vite-wasm.mjs"],
  plugins: [wasmInstance],
  entry: {
    export: "src/export.ts",
  },
  deps: {
    neverBundle: ["react"],
  },
  // Without this the declarations keep a bare `import "react"`, which fails where it isn't installed.
  treeshake: {
    moduleSideEffects: "no-external",
  },
  format: ["esm", "cjs"],
  dts: true,
  publint: {
    enabled: "ci-only",
    level: "error",
  },
  clean: true,
  outDir: "dist",
  outputOptions: {
    exports: "named",
  },
});

export default config;
