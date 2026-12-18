import { defineConfig, type UserConfig } from "tsdown";

const config: UserConfig = defineConfig({
  entry: {
    index: "src/index.ts",
    response: "src/response/index.ts",
    node: "src/node/index.ts",
    wasm: "src/wasm/index.ts",
    "pdf/index": "src/pdf/index.ts",
    "wasm/pdf": "src/wasm/pdf.ts",
    "paint/index": "src/paint/index.ts",
    "helpers/index": "src/helpers/index.ts",
  },
  format: ["esm", "cjs"],
  // `require("takumi-js/wasm")` keeps the names it re-exports beside its default.
  cjsDefault: false,
  dts: true,
  publint: {
    enabled: "ci-only",
    level: "error",
  },
  clean: true,
  outDir: "dist",
});

export default config;
