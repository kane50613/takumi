import module from "../pkg/takumi_pdf_wasm_bg.wasm";
import { preload } from "../dist/preload.mjs";

preload({ module });

export * from "../dist/export.mjs";
