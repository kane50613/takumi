import type { Cache, SharedCacheOptions } from "@takumi-rs/bindings-js";
import type { FontLoader } from "@takumi-rs/core";
import { loadBackend, loadPaintBackend } from "./backend";
import { RendererProvider } from "./backend/renderer";
import { type PaintFunction, paintFunction } from "./paint";
import { type PdfFunctions, pdfFunctions } from "./pdf";
import { type RenderFunctions, renderFunctions } from "./render";

/** Options for a {@link Renderer}. */
export type RendererOptions = {
  /** The cache the renderer keeps across renders, as `cache.configure` sets it. */
  cache?: SharedCacheOptions;
  /** Fonts every render can use, registered on the first render and kept until it is disposed. */
  fonts?: FontLoader[];
};

/**
 * A renderer with its own fonts, cache, and memory, apart from the one `render` shares. The
 * constructor loads nothing: the backend and `fonts` load on the first render, so a renderer can
 * be built where I/O is not allowed, such as a Worker's global scope. Its methods stay bound, so
 * they can be passed on alone.
 *
 * @example
 * ```tsx
 * import { Renderer } from "takumi-js";
 *
 * using renderer = new Renderer({ fonts: ["https://example.com/Inter.woff2"] });
 * const png = await renderer.render(<div tw="text-6xl">Hello</div>, { width: 1200, height: 630 });
 * const pdf = await renderer.renderPdf(<Invoice />, { size: "a4" });
 * ```
 */
export class Renderer {
  /** The renderer's cache. */
  readonly cache: Cache;
  /** Renders an image, or with `format: "svg"` an SVG document, as the top-level `render` does. */
  readonly render: RenderFunctions["render"];
  /** Lays out an input without painting it, as the top-level `measure` does. */
  readonly measure: RenderFunctions["measure"];
  /** Renders scenes into an animated image, as the top-level `renderAnimation` does. */
  readonly renderAnimation: RenderFunctions["renderAnimation"];
  /** Renders a PDF, as the top-level `renderPdf` does. */
  readonly renderPdf: PdfFunctions["renderPdf"];
  /** Lays out an input as a PDF, as the top-level `measurePdf` does. */
  readonly measurePdf: PdfFunctions["measurePdf"];
  /** Returns a paint tree, as the top-level `paint` does. */
  readonly paint: PaintFunction;
  /** Rejects new calls and releases the renderer once its active calls settle. */
  readonly dispose: () => void;

  constructor(options: RendererOptions = {}) {
    const provider = new RendererProvider(loadBackend, options.fonts, loadPaintBackend);
    const images = renderFunctions(provider);
    const pdf = pdfFunctions(provider);

    if (options.cache) {
      provider.cache.configure(options.cache);
    }

    this.cache = provider.cache;
    this.render = images.render;
    this.measure = images.measure;
    this.renderAnimation = images.renderAnimation;
    this.renderPdf = pdf.renderPdf;
    this.measurePdf = pdf.measurePdf;
    this.paint = paintFunction(provider);
    this.dispose = () => provider.dispose();
  }

  [Symbol.dispose](): void {
    this.dispose();
  }
}
