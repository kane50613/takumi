import url from "../pkg/takumi_paint_wasm_bg.wasm?url";
import * as wasm from "../dist/export.mjs";
import { resolveWasm } from "../dist/vite-wasm.mjs";

if (typeof process !== "undefined" && process.versions?.node != null) {
  // Nitro 2 traces this file but its output loads node.mjs at runtime, so name it for the tracer.
  // Vite's module runner throws on import.meta.resolve, and the hint is only for the tracer.
  try {
    import.meta.resolve("./node.mjs");
  } catch {}
}

wasm.default({ module_or_path: resolveWasm(url, import.meta.url) });

export * from "../dist/export.mjs";
export default wasm.default;
