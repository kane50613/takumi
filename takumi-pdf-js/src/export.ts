import type { Cache } from "@takumi-rs/bindings-js";
import {
  BackendPdfRenderer,
  type Renderer,
  type RendererFunctions,
  renderFunctions,
  rendererOn,
} from "./renderer";
import { type WasmRendererChoice, type WasmRendererOptions, wasmBackend } from "./wasm";

export * from "./api";
export type { WasmRendererChoice, WasmRendererOptions } from "./wasm";
export type { Renderer } from "./renderer";

/**
 * A renderer with its own fonts and memory, apart from the one `render` shares. `dispose` releases
 * its WebAssembly memory.
 *
 * @example
 * ```tsx
 * import { createRenderer } from "takumi-pdf/no-init";
 * import wasmUrl from "takumi-pdf/wasm-url";
 *
 * using renderer = createRenderer({ module: fetch(wasmUrl) });
 * const pdf = await renderer.render(<Invoice />);
 * ```
 */
export function createRenderer(options?: WasmRendererOptions): Renderer {
  return rendererOn(wasmBackend, options);
}

const shared = new BackendPdfRenderer(wasmBackend);
const functions: RendererFunctions<WasmRendererChoice> = renderFunctions(() => shared);

/** The cache of the renderer {@link render} and {@link measure} share. */
export const cache: Cache = shared.cache;

/** Renders a node tree, JSX, or an HTML string to PDF bytes with a shared renderer. */
export const render: RendererFunctions<WasmRendererChoice>["render"] = functions.render;

/** Lays out a node tree as {@link render} would, without rendering it, and returns its size in CSS px. */
export const measure: RendererFunctions<WasmRendererChoice>["measure"] = functions.measure;
