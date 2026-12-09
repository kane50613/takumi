import { readFileSync } from "node:fs";
import * as wasm from "../dist/export.mjs";
import wasmPath from "../pkg/takumi_paint_wasm_bg.wasm";

wasm.initSync({ module: readFileSync(new URL(wasmPath, import.meta.url)) });

export * from "../dist/export.mjs";
export default wasm.default;
