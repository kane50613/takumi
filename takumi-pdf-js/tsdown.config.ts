import { defineConfig, type UserConfig } from "tsdown";
import { wasmInstance } from "../scripts/wasm-instance";

const config: UserConfig = defineConfig({
  copy: ["../scripts/vite-wasm.mjs"],
  plugins: [wasmInstance],
  entry: {
    binding: "src/binding.ts",
    export: "src/export.ts",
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
