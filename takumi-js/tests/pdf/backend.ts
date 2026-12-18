import type { Reported } from "@takumi-rs/bindings-js";
import type { Cache, RenderInput } from "takumi-js";
import type * as pdf from "takumi-js/pdf";

// The entry the PDF tests render on: `takumi-js/pdf` on the native addon where CI built it and sets
// `TAKUMI_PDF_NATIVE`, else `takumi-js/wasm/pdf`.
export const native: boolean = process.env.TAKUMI_PDF_NATIVE === "1";

const entry: typeof pdf = native
  ? await import("takumi-js/pdf")
  : await import("takumi-js/wasm/pdf");

export const cache: typeof pdf.cache = entry.cache;
export const render: typeof pdf.render = entry.render;
export const PageNumber: typeof pdf.PageNumber = entry.PageNumber;
export const TotalPages: typeof pdf.TotalPages = entry.TotalPages;

/** A renderer from `createRenderer`, with the PDF functions bound to it. */
export type PdfRenderer = {
  render: typeof pdf.render;
  measure: typeof pdf.measure;
  readonly cache: Cache;
  dispose(): void;
  [Symbol.dispose](): void;
};

/** A renderer of its own, whose `render` and `measure` write PDFs on it. */
export function createRenderer(options?: pdf.RendererOptions): PdfRenderer {
  const renderer = entry.createRenderer(options);

  function render(
    node: RenderInput,
    options: pdf.RenderOptions & { report: true },
  ): Promise<Reported<Uint8Array<ArrayBuffer>>>;
  function render(node: RenderInput, options?: pdf.RenderOptions): Promise<Uint8Array<ArrayBuffer>>;
  function render(
    node: RenderInput,
    options?: pdf.RenderOptions,
  ): Promise<Uint8Array<ArrayBuffer> | Reported<Uint8Array<ArrayBuffer>>> {
    return entry.render(node, { ...options, renderer });
  }

  return {
    render,
    measure: (node, measureOptions) => entry.measure(node, { ...measureOptions, renderer }),
    cache: renderer.cache,
    dispose: () => renderer.dispose(),
    [Symbol.dispose]: () => renderer.dispose(),
  };
}
