import { useNative } from "../dist/binding.mjs";
import { core } from "./core.mjs";

useNative({
  core,
  wasm: () => import("../pkg/takumi_pdf_wasm_bg.wasm?module").then(({ default: module }) => module),
});

export * from "../dist/export.mjs";
export { default } from "../dist/export.mjs";
