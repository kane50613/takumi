import { readFile } from "node:fs/promises";
import { setWasmReader } from "../dist/native-backend.mjs";
import wasmPath from "../pkg/takumi_pdf_wasm_bg.wasm";

setWasmReader(() => readFile(new URL(wasmPath, import.meta.url)));

export * from "../dist/native.mjs";
export { default } from "../dist/native.mjs";
