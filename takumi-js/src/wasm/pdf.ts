import { type PdfBackend, type PdfFunctions, pdfFunctions } from "../backend/pdf";
import { RendererProvider } from "../backend/renderer";
import { loadBackend } from "../backend/wasm";
import type { BackendModule } from "../backend/wasm-init";
import { sharedProvider, type WasmRendererChoice, type WasmRendererOptions } from "../portable";
import { type Owned, ownedBy } from "../renderer";

export * from "../common";
export { cache } from "../portable";
export type { WasmRendererChoice, WasmRendererOptions } from "../portable";
export * from "../pdf/types";

// Its own entry, so a render that never writes a PDF never loads the PDF chunk.
const load = (): Promise<PdfBackend> => import("@takumi-rs/wasm/pdf");
const shared = pdfFunctions<WasmRendererChoice, BackendModule>(
  sharedProvider,
  load,
  (choice) => choice?.module,
);

/** A PDF renderer that owns its fonts, cache, and memory, apart from the one `render` shares. */
export type Renderer = PdfFunctions & Owned;

/**
 * A WebAssembly PDF renderer with its own fonts, cache, and memory, apart from the one
 * {@link render} shares.
 *
 * @example
 * ```tsx
 * import { createRenderer } from "takumi-js/wasm/pdf";
 *
 * using renderer = createRenderer({ fonts: ["https://example.com/Inter.woff2"] });
 * const pdf = await renderer.render(<Invoice />);
 * ```
 */
export function createRenderer(options?: WasmRendererOptions): Renderer {
  const provider = new RendererProvider<BackendModule>(loadBackend, options?.fonts);

  return {
    ...pdfFunctions(provider, load, () => options?.module),
    ...ownedBy(provider, options),
  };
}

/**
 * Renders a node tree, JSX, or an HTML string to PDF bytes with WebAssembly, on the renderer
 * `takumi-js/wasm` renders images on, so the two share fonts, caches, and memory.
 *
 * @example
 * ```tsx
 * import { render } from "takumi-js/wasm/pdf";
 *
 * const pdf = await render(<Invoice />, { size: "a4", margin: 48 });
 * ```
 */
export const render: PdfFunctions<WasmRendererChoice>["render"] = shared.render;

/** Lays out a node tree as {@link render} would, without rendering it, and returns its size in CSS px. */
export const measure: PdfFunctions<WasmRendererChoice>["measure"] = shared.measure;
