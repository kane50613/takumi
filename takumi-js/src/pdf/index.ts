import { type PdfBackend, type PdfFunctions, pdfFunctions } from "../backend/pdf";
import { renderers } from "../native";
import type { NativeRendererChoice } from "../render";
import type { Renderer } from "../renderer";

export * from "../common";
export { cache, createRenderer } from "../native";
export type { Renderer, RendererOptions } from "../renderer";
export * from "./types";

/** The native entry's choice of renderer: one `createRenderer` made, else the shared one. */
export type PdfRendererChoice = {
  /** A renderer from `createRenderer`, whose fonts and cache the PDF shares with its images. */
  renderer?: Renderer<NativeRendererChoice>;
};

// The addon's module holds the PDF functions beside the renderer.
const load = (): Promise<PdfBackend> => import("@takumi-rs/core");
const functions = pdfFunctions<PdfRendererChoice, never>(renderers, load, () => undefined);

/**
 * Renders a node tree, JSX, or an HTML string to PDF bytes on the native renderer `takumi-js`
 * renders images on, or on `renderer`, so the two share fonts and caches.
 *
 * @example
 * ```tsx
 * import { createRenderer, render } from "takumi-js/pdf";
 *
 * const pdf = await render(<Invoice />, { size: "a4", margin: 48 });
 *
 * using renderer = createRenderer({ fonts: ["https://example.com/Inter.woff2"] });
 * const own = await render(<Invoice />, { renderer });
 * ```
 */
export const render: PdfFunctions<PdfRendererChoice>["render"] = functions.render;

/** Lays out a node tree as {@link render} would, without rendering it, and returns its size in CSS px. */
export const measure: PdfFunctions<PdfRendererChoice>["measure"] = functions.measure;
