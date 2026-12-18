import { WasmModule } from "@takumi-rs/bindings-js";
import initWasm, {
  type InitInput,
  type InitOutput,
  initSync as initWasmSync,
  PdfRenderer as PdfRendererInternal,
  type SyncInitInput,
} from "../pkg/takumi_pdf_wasm";
import type { PdfBackend } from "./renderer";

const wasm = new WasmModule(initWasm, initWasmSync);

/** The wasm binding, which renders on the calling thread. */
export const wasmBackend: PdfBackend = {
  module: wasm,
  create: (options) => new PdfRendererInternal(options),
};

/** Loads the wasm module for `takumi-pdf/no-init`. The other entries load it automatically. */
export default function init(
  source?: { module_or_path: InitInput | Promise<InitInput> } | InitInput | Promise<InitInput>,
): Promise<InitOutput> {
  return wasm.init(source);
}

/** Loads the wasm module from its bytes or a compiled `WebAssembly.Module`. */
export function initSync(source: { module: SyncInitInput } | SyncInitInput): InitOutput {
  return wasm.initSync(source);
}
