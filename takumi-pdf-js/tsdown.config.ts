import { defineConfig, type UserConfig } from "tsdown";
import { wasmInstance } from "../scripts/wasm-instance";

const config: UserConfig = defineConfig({
  copy: ["../scripts/vite-wasm.mjs"],
  plugins: [wasmInstance],
  entry: {
    binding: "src/binding.ts",
    runtime: "src/runtime.ts",
    export: "src/export.ts",
    "wasm-glue": "src/wasm-glue.ts",
    primitives: "src/primitives.ts",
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
