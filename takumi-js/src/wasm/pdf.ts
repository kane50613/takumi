import { type PdfBackend, type PdfFunctions, pdfFunctions } from "../backend/pdf";
import type { BackendModule } from "../backend/wasm-init";
import { renderers, type WasmRendererChoice } from "../portable";
import type { Renderer } from "../renderer";

export * from "../common";
export { cache, createRenderer } from "../portable";
export type { WasmRendererChoice, WasmRendererOptions } from "../portable";
export type { Renderer } from "../renderer";
export * from "../pdf/types";

/** The WebAssembly entry's choice of binary, and of renderer: one `createRenderer` made, else the shared one. */
export type WasmPdfRendererChoice = WasmRendererChoice & {
  /** A renderer from `createRenderer`, whose fonts and cache the PDF shares with its images. */
  renderer?: Renderer<Record<never, never>>;
};

// Its own entry, so a render that never writes a PDF never loads the PDF chunk.
const load = (): Promise<PdfBackend> => import("@takumi-rs/wasm/pdf");
const functions = pdfFunctions<WasmPdfRendererChoice, BackendModule>(
  renderers,
  load,
  (choice) => choice?.module,
);

/**
 * Renders a node tree, JSX, or an HTML string to PDF bytes with WebAssembly, on the renderer
 * `takumi-js/wasm` renders images on, or on `renderer`, so the two share fonts, caches, and memory.
 *
 * @example
 * ```tsx
 * import { createRenderer, render } from "takumi-js/wasm/pdf";
 *
 * const pdf = await render(<Invoice />, { size: "a4", margin: 48 });
 *
 * using renderer = createRenderer({ fonts: ["https://example.com/Inter.woff2"] });
 * const own = await render(<Invoice />, { renderer });
 * ```
 */
export const render: PdfFunctions<WasmPdfRendererChoice>["render"] = functions.render;

/** Lays out a node tree as {@link render} would, without rendering it, and returns its size in CSS px. */
export const measure: PdfFunctions<WasmPdfRendererChoice>["measure"] = functions.measure;
