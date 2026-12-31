import { defineConfig, type UserConfig } from "tsdown";
import { wasmInstance } from "../scripts/wasm-instance";

const config: UserConfig = defineConfig({
  plugins: [wasmInstance],
  entry: {
    export: "src/export.ts",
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
