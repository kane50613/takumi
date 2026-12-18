import { readFileSync } from "node:fs";
import { preload } from "../dist/preload.mjs";
import wasmPath from "../pkg/takumi_paint_wasm_bg.wasm";

preload(readFileSync(new URL(wasmPath, import.meta.url)));

export * from "../dist/export.mjs";
