import { useNative } from "../dist/binding.mjs";
import { core } from "./core.mjs";

useNative({
  core,
  wasm: () => import("../pkg/takumi_pdf_wasm_bg.wasm?module").then(({ default: module }) => module),
  wasmGlue: () => import("../dist/wasm-glue.mjs"),
});

export * from "../dist/runtime.mjs";
export { default } from "../dist/runtime.mjs";
