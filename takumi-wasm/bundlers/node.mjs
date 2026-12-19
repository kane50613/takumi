import { readFileSync } from "node:fs";
import * as wasm from "../dist/export.mjs";

const wasmBytes = readFileSync(new URL("../pkg/takumi_wasm_bg.wasm", import.meta.url));

wasm.initSync({ module: wasmBytes });
wasm.readChunksWith((chunk) =>
  readFileSync(new URL(`../pkg/takumi_wasm_${chunk}.wasm`, import.meta.url)),
);

export * from "../dist/export.mjs";
export default wasm.default;
