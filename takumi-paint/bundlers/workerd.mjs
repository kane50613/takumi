import module from "../pkg/takumi_paint_wasm_bg.wasm";
import { preload } from "../dist/preload.mjs";

preload({ module });

export * from "../dist/export.mjs";
