import { readFile } from "node:fs/promises";
import { initWasm } from "./wasm-init";
import type { LoadBackend } from "./types";

// A WebContainer always has `node_modules`, so the binary is found there when it is needed. A
// reference a bundler or file tracer can follow would ship it with every native deployment.
async function readBinary() {
  const { createRequire } = process.getBuiltinModule("node:module");
  const { resolve } = createRequire(createRequire(import.meta.url).resolve("takumi-js"));

  return readFile(resolve("@takumi-rs/wasm/takumi_wasm_bg.wasm"));
}

export const loadBackend: LoadBackend = (module) => initWasm(module, readBinary);
