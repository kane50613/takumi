import type { RenderInput, Reported } from "@takumi-rs/bindings-js";
import {
  type MeasuredSize,
  type MeasureOptions,
  measurePdfOn,
  type RenderOptions,
  renderPdfOn,
} from "@takumi-rs/bindings-js/pdf";
import { bindingOf } from "./binding";
import { loadChunk } from "./chunks";
import type { Renderer } from "./export";

export * from "@takumi-rs/bindings-js/pdf";

/** Loads the PDF chunk, unless a render already did. */
const loadPdf = () => loadChunk("pdf", () => import("@takumi-rs/wasm/chunks/pdf"));

/**
 * Renders a node tree, JSX, or an HTML string to PDF bytes on `renderer`, with the fonts and cache
 * its image renders use.
 */
export function renderPdf(
  renderer: Renderer,
  node: RenderInput,
  options: RenderOptions & { report: true },
): Promise<Reported<Uint8Array<ArrayBuffer>>>;
export function renderPdf(
  renderer: Renderer,
  node: RenderInput,
  options?: RenderOptions,
): Promise<Uint8Array<ArrayBuffer>>;
export async function renderPdf(
  renderer: Renderer,
  node: RenderInput,
  options?: RenderOptions,
): Promise<Uint8Array<ArrayBuffer> | Reported<Uint8Array<ArrayBuffer>>> {
  await loadPdf();

  const { inner, fonts } = bindingOf(renderer);

  return renderPdfOn(inner, fonts, node, options);
}

/** Lays out a node tree on `renderer` as {@link renderPdf} would, and returns its size in CSS px. */
export async function measurePdf(
  renderer: Renderer,
  node: RenderInput,
  options?: MeasureOptions,
): Promise<MeasuredSize> {
  await loadPdf();

  const { inner, fonts } = bindingOf(renderer);

  return measurePdfOn(inner, fonts, node, options);
}
