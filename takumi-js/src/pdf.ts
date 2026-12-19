import type { RenderInput, Reported } from "@takumi-rs/bindings-js";
import type {
  MeasuredSize,
  MeasureOptions as MeasurePdfOptions,
  RenderOptions as RenderPdfOptions,
} from "@takumi-rs/bindings-js/pdf";
import { loadPdf } from "./backend";
import type { RendererProvider } from "./backend/renderer";
import { shared } from "./shared";

export type { MeasurePdfOptions, RenderPdfOptions };

/** The functions that write PDFs, on the shared renderer or one of your own. */
export type PdfFunctions = {
  renderPdf: {
    (
      input: RenderInput,
      options: RenderPdfOptions & { report: true },
    ): Promise<Reported<Uint8Array<ArrayBuffer>>>;
    (input: RenderInput, options?: RenderPdfOptions): Promise<Uint8Array<ArrayBuffer>>;
  };
  measurePdf(input: RenderInput, options?: MeasurePdfOptions): Promise<MeasuredSize>;
};

// The PDF functions are free functions, not methods of `RendererProvider`, so a bundle that never
// writes a PDF leaves out the PDF code, and on WebAssembly that chunk of the binary.

/** Builds the PDF functions on `provider`'s renderer. */
export function pdfFunctions(provider: RendererProvider): PdfFunctions {
  function renderPdf(
    input: RenderInput,
    options: RenderPdfOptions & { report: true },
  ): Promise<Reported<Uint8Array<ArrayBuffer>>>;
  function renderPdf(
    input: RenderInput,
    options?: RenderPdfOptions,
  ): Promise<Uint8Array<ArrayBuffer>>;
  function renderPdf(
    input: RenderInput,
    options?: RenderPdfOptions,
  ): Promise<Uint8Array<ArrayBuffer> | Reported<Uint8Array<ArrayBuffer>>> {
    return provider.use(async (renderer) => (await loadPdf()).renderPdf(renderer, input, options));
  }

  return {
    renderPdf,
    measurePdf: (input, options) =>
      provider.use(async (renderer) => (await loadPdf()).measurePdf(renderer, input, options)),
  };
}

/**
 * Renders JSX, an HTML string, or an element tree to PDF bytes on the renderer {@link render}
 * shares, so a PDF and an image share registered fonts and caches.
 *
 * @example
 * ```tsx
 * import { renderPdf } from "takumi-js";
 *
 * const pdf = await renderPdf(<Invoice />, { size: "a4", margin: 48 });
 * ```
 */
export function renderPdf(
  input: RenderInput,
  options: RenderPdfOptions & { report: true },
): Promise<Reported<Uint8Array<ArrayBuffer>>>;
export function renderPdf(
  input: RenderInput,
  options?: RenderPdfOptions,
): Promise<Uint8Array<ArrayBuffer>>;
export function renderPdf(
  input: RenderInput,
  options?: RenderPdfOptions,
): Promise<Uint8Array<ArrayBuffer> | Reported<Uint8Array<ArrayBuffer>>> {
  return pdfFunctions(shared).renderPdf(input, options);
}

/**
 * Lays out JSX, an HTML string, or an element tree as {@link renderPdf} would, without rendering it,
 * and returns its size in CSS px.
 */
export function measurePdf(input: RenderInput, options?: MeasurePdfOptions): Promise<MeasuredSize> {
  return pdfFunctions(shared).measurePdf(input, options);
}
