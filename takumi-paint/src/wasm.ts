import { WasmModule, type WasmSource } from "@takumi-rs/bindings-js";
import initWasm, {
  type InitInput,
  type InitOutput,
  initSync as initWasmSync,
  type SyncInitInput,
} from "../pkg/takumi_paint_wasm";
import type { RendererOptions } from "./export";

export const wasm: WasmModule<InitInput, SyncInitInput, InitOutput> = new WasmModule(
  initWasm,
  initWasmSync,
);

/** The entry's choice of binary, which the first paint or renderer to load it decides. */
export type WasmRendererChoice = {
  /** The WebAssembly binary, loaded once for every renderer. */
  module?: WasmSource<InitInput>;
};

/** Options for `createRenderer`. */
export type WasmRendererOptions = RendererOptions & WasmRendererChoice;

/** Starts loading the binary a bundler entry carries, which paints then wait for. */
export function preload(source: WasmSource<InitInput>): void {
  void wasm.whenLoaded(source);
}
