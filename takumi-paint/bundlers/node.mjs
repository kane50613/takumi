import { readFileSync } from "node:fs";
import { preload } from "../dist/preload.mjs";

preload(readFileSync(new URL("../pkg/takumi_paint_wasm_bg.wasm", import.meta.url)));

export * from "../dist/export.mjs";
