import type { RenderInput, Reported } from "@takumi-rs/bindings-js";
import type {
  MeasuredSize,
  MeasureOptions,
  RenderOptions as PdfRenderOptions,
} from "@takumi-rs/bindings-js/pdf";
import type { Renderers } from "./renderer";
import type { BackendRenderer } from "./types";

/** The PDF functions of a backend, which render on a renderer it made. */
export type PdfBackend = {
  renderPdf(
    renderer: BackendRenderer,
    node: RenderInput,
    options?: PdfRenderOptions,
  ): Promise<Uint8Array<ArrayBuffer> | Reported<Uint8Array<ArrayBuffer>>>;
  measurePdf(
    renderer: BackendRenderer,
    node: RenderInput,
    options?: MeasureOptions,
  ): Promise<MeasuredSize>;
};

/** An entry's PDF functions, with `TChoice` beside their options. */
export type PdfFunctions<TChoice = Record<never, never>> = {
  /** Renders a node tree, JSX, or an HTML string to PDF bytes. */
  render(
    node: RenderInput,
    options: PdfRenderOptions & TChoice & { report: true },
  ): Promise<Reported<Uint8Array<ArrayBuffer>>>;
  render(node: RenderInput, options?: PdfRenderOptions & TChoice): Promise<Uint8Array<ArrayBuffer>>;
  /** Lays out a node tree without rendering it and returns its size in CSS px. */
  measure(node: RenderInput, options?: MeasureOptions & TChoice): Promise<MeasuredSize>;
};

/**
 * The PDF functions of a backend's `renderers`: on the renderer a call names as `renderer`, else on
 * the shared one with the binary `module` picks, calling the backend `load` resolves to.
 *
 * @internal
 */
export function pdfFunctions<TChoice extends { module?: unknown; renderer?: object }, TModule>(
  renderers: Renderers<TModule>,
  load: () => Promise<PdfBackend>,
  module: (choice: TChoice | undefined) => TModule | undefined,
): PdfFunctions<TChoice> {
  function render(
    node: RenderInput,
    options: PdfRenderOptions & TChoice & { report: true },
  ): Promise<Reported<Uint8Array<ArrayBuffer>>>;
  function render(
    node: RenderInput,
    options?: PdfRenderOptions & TChoice,
  ): Promise<Uint8Array<ArrayBuffer>>;
  function render(
    node: RenderInput,
    options?: PdfRenderOptions & TChoice,
  ): Promise<Uint8Array<ArrayBuffer> | Reported<Uint8Array<ArrayBuffer>>> {
    // The binding ignores `module` and `renderer`, which pick the renderer.
    return renderers.use(options?.renderer, module(options), async (renderer) =>
      (await load()).renderPdf(renderer, node, options),
    );
  }

  return {
    render,
    measure: (node, options) =>
      renderers.use(options?.renderer, module(options), async (renderer) =>
        (await load()).measurePdf(renderer, node, options),
      ),
  };
}
