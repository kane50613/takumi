import { loadBackend } from "../backend/native";
import { type PdfBackend, type PdfFunctions, pdfFunctions } from "../backend/pdf";
import { RendererProvider } from "../backend/renderer";
import { sharedProvider } from "../native";
import { type Owned, ownedBy, type RendererOptions } from "../renderer";

export { cache } from "../native";
export * from "../common";
export * from "./types";

// The addon's module holds the PDF functions beside the renderer.
const load = (): Promise<PdfBackend> => import("@takumi-rs/core");
const shared = pdfFunctions(sharedProvider, load, () => undefined);

/** A PDF renderer that owns its fonts, cache, and memory, apart from the one `render` shares. */
export type Renderer = PdfFunctions & Owned;

/**
 * A native PDF renderer with its own fonts and cache, apart from the one {@link render} shares.
 *
 * @example
 * ```tsx
 * import { createRenderer } from "takumi-js/pdf";
 *
 * using renderer = createRenderer({ fonts: ["https://example.com/Inter.woff2"] });
 * const pdf = await renderer.render(<Invoice />);
 * ```
 */
export function createRenderer(options?: RendererOptions): Renderer {
  const provider = new RendererProvider(loadBackend, options?.fonts);

  return { ...pdfFunctions(provider, load, () => undefined), ...ownedBy(provider, options) };
}

/**
 * Renders a node tree, JSX, or an HTML string to PDF bytes on the native renderer `takumi-js`
 * renders images on, so the two share fonts and caches.
 *
 * @example
 * ```tsx
 * import { render } from "takumi-js/pdf";
 *
 * const pdf = await render(<Invoice />, { size: "a4", margin: 48 });
 * ```
 */
export const render: PdfFunctions["render"] = shared.render;

/** Lays out a node tree as {@link render} would, without rendering it, and returns its size in CSS px. */
export const measure: PdfFunctions["measure"] = shared.measure;
