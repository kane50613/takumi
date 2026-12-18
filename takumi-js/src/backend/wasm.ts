import type { Backend, PaintBackend, PdfBackend } from "./types";
import { initWasm } from "./wasm-init";

// The binary loads lazily, since `@takumi-rs/wasm/auto` instantiates it as soon as Node.js
// evaluates it. `@takumi-rs/wasm` is imported as that loader imports it, so a CommonJS build
// initializes the instance the loader initialized, not a second CommonJS one.
export const loadBackend = (): Promise<Backend> =>
  initWasm(
    () => import("@takumi-rs/wasm"),
    () => import("@takumi-rs/wasm/auto"),
  );

// Each output's code loads on its first use, so a bundle that never writes a PDF or paints a tree
// leaves out that chunk of the binary.
export const loadPdf = (): Promise<PdfBackend> => import("@takumi-rs/wasm/pdf");

/** Paint trees paint on the renderer images render on. */
export const loadPaintBackend: (() => Promise<Backend>) | undefined = undefined;

export const loadPaint = (): Promise<PaintBackend> => import("@takumi-rs/wasm/paint");
