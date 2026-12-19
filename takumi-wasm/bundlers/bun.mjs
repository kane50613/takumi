import { readFileSync } from "node:fs";
import * as wasm from "../dist/export.mjs";
import wasmPath from "../pkg/takumi_wasm_bg.wasm";

wasm.initSync({ module: readFileSync(new URL(wasmPath, import.meta.url)) });
wasm.readChunksWith((chunk) =>
  readFileSync(new URL(`../pkg/takumi_wasm_${chunk}.wasm`, import.meta.url)),
);

export * from "../dist/export.mjs";
export default wasm.default;
