import { setWasmReader } from "../dist/native-backend.mjs";

setWasmReader(() =>
  import("../pkg/takumi_pdf_wasm_bg.wasm?module").then(({ default: module }) => module),
);

export * from "../dist/native.mjs";
export { default } from "../dist/native.mjs";
