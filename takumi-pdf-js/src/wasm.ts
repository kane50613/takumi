import { WasmModule, type WasmSource } from "@takumi-rs/bindings-js";
import initWasm, {
  type InitInput,
  initSync as initWasmSync,
  PdfRenderer as PdfRendererInternal,
} from "../pkg/takumi_pdf_wasm";
import type { RendererOptions } from "./api";
import type { PdfBackend } from "./renderer";

const wasm = new WasmModule(initWasm, initWasmSync);

/** The wasm binding, which renders on the calling thread. */
export const wasmBackend: PdfBackend = {
  module: wasm,
  create: (options) => new PdfRendererInternal(options),
};

/** The WebAssembly entry's choice of binary, which the first render or renderer to load it decides. */
export type WasmRendererChoice = {
  /** The WebAssembly binary, loaded once for every renderer. */
  module?: WasmSource<InitInput>;
};

/** Options for `createRenderer` on WebAssembly. */
export type WasmRendererOptions = RendererOptions & WasmRendererChoice;

/** Starts loading the binary a bundler entry carries, which renders then wait for. */
export function preload(source: WasmSource<InitInput>): void {
  void wasm.whenLoaded(source);
}
