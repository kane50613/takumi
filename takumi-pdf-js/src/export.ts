import type { RendererOptions } from "../pkg/takumi_pdf_wasm";
import { BackendPdfRenderer, type SharedRenderer, sharedRenderer } from "./renderer";
import { wasmBackend } from "./wasm";

export * from "./api";
export { default, initSync } from "./wasm";

/** A PDF renderer holding registered fonts. Reuse one instance across renders. */
export class PdfRenderer extends BackendPdfRenderer {
  constructor(options?: RendererOptions) {
    super(wasmBackend, options);
  }
}

const shared = sharedRenderer(() => new PdfRenderer());

/** Prepares with a lazily created shared {@link PdfRenderer}. */
export const prepare: SharedRenderer["prepare"] = shared.prepare;

/** Renders with a lazily created shared {@link PdfRenderer}. */
export const render: SharedRenderer["render"] = shared.render;

/** Measures with a lazily created shared {@link PdfRenderer}. */
export const measure: SharedRenderer["measure"] = shared.measure;
