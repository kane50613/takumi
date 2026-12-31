import { readFile } from "node:fs/promises";
import { createRequire } from "node:module";
import { useNative } from "../dist/binding.mjs";
import { core } from "./core.mjs";

const require = createRequire(import.meta.url);

useNative({
  core,
  // A bundler that inlines this file may leave the binary behind, so look the package up next.
  wasm: () =>
    readFile(new URL("../pkg/takumi_pdf_wasm_bg.wasm", import.meta.url)).catch(() =>
      readFile(require.resolve(/* turbopackIgnore: true */ "takumi-pdf/takumi_pdf_wasm_bg.wasm")),
    ),
  wasmGlue: () => import("../dist/wasm-glue.mjs"),
  wasmGlueSync: () => require("../dist/wasm-glue.cjs"),
});

export * from "../dist/runtime.mjs";
export { default } from "../dist/runtime.mjs";
