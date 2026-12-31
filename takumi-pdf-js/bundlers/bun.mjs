import { readFile } from "node:fs/promises";
import { useNative } from "../dist/binding.mjs";
import wasmPath from "../pkg/takumi_pdf_wasm_bg.wasm";
import { core } from "./core.mjs";

useNative({
  core,
  wasm: () => readFile(new URL(wasmPath, import.meta.url)),
  wasmGlue: () => import("../dist/wasm-glue.mjs"),
});

export * from "../dist/runtime.mjs";
export { default } from "../dist/runtime.mjs";
