import { readFile } from "node:fs/promises";
import { useNative } from "../dist/binding.mjs";
import wasmPath from "../pkg/takumi_pdf_wasm_bg.wasm";
import { core } from "./core.mjs";

useNative({ core, wasm: () => readFile(new URL(wasmPath, import.meta.url)) });

export * from "../dist/export.mjs";
export { default } from "../dist/export.mjs";
