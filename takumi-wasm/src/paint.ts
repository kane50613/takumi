import {
  type CssInput,
  type FallbacksLoader,
  type FontLoader,
  type RenderImagesInput,
  type RenderInput,
  type TakumiWarning,
  resolveDocument,
  runJob,
  sheetsOf,
  splitExtras,
  toNativeSource,
} from "@takumi-rs/bindings-js";
import { RenderedPaint } from "../pkg/takumi_wasm";
import { bindingOf } from "./binding";
import { loadChunk } from "./chunks";
import type { Renderer } from "./export";
import { type PaintTree, PaintTreeView } from "./paint-tree";

export type {
  BlendMode,
  ColorStop,
  CornerRadii,
  DecodedImage,
  ElementInfo,
  Filter,
  Glyph,
  Gradient,
  IgnoredDeclaration,
  ImagePaint,
  Matrix,
  Paint,
  Point,
  Rect,
  Rgba,
  Role,
  Sampling,
  Shape,
  Spread,
  Stroke,
} from "../pkg/takumi_wasm";
export type {
  BoxNode,
  Drawable,
  Effects,
  Font,
  ImageNode,
  PaintNode,
  PaintStep,
  PaintTree,
  SerializedPaintTree,
  TextNode,
  TextRun,
} from "./paint-tree";

/** Options for `paint`. */
export type PaintOptions = {
  /** Canvas width in device pixels. Omit to size the canvas to the content. */
  width?: number;
  /** Canvas height in device pixels. Omit to size the canvas to the content. */
  height?: number;
  /** Device pixels per CSS px; scales every CSS length. @default 1 */
  devicePixelRatio?: number;
  /** Fonts to register before layout, deduped against earlier registrations. */
  fonts?: FontLoader[] | Promise<FontLoader[]>;
  /** Images to use as they are, keyed by the `src` nodes reference them with, and how to fetch the rest. */
  images?: RenderImagesInput;
  /** CSS to apply before layout: stylesheet text, or rules written as objects. */
  css?: CssInput | readonly CssInput[];
  /** Per-render font stack: ordered family names used as the fallback chain. */
  fontFamilies?: string[];
  /** Default BCP-47 language tag applied to the root. */
  lang?: string;
  /**
   * The scheme `prefers-color-scheme` matches, and the one `light-dark()` picks on elements
   * whose `color-scheme` lists it.
   * @default "light"
   */
  colorScheme?: "light" | "dark";
  /** Returns fonts and images for the graphemes no font of the document draws. */
  loadFallbacks?: FallbacksLoader;
  /** Receives each warning the paint gives in place of the console. What it throws rejects the paint. */
  onWarning?: (warning: TakumiWarning) => void;
  /** Stops the paint before it reads the document. */
  signal?: AbortSignal;
};

/** Whether `output` is a painted tree. */
function isPainted(output: unknown): output is RenderedPaint {
  return output instanceof RenderedPaint;
}

/**
 * Lays out a render input on `renderer` and returns what painting it would draw, with the fonts and
 * cache its image renders use.
 */
export async function paint(
  renderer: Renderer,
  node: RenderInput,
  options: PaintOptions = {},
): Promise<PaintTree> {
  const {
    extras,
    layout: { css, ...rest },
  } = splitExtras(options);

  await loadChunk("paint", () => import("@takumi-rs/wasm/chunks/paint"));

  const { inner, fonts } = bindingOf(renderer);
  const main = toNativeSource(await resolveDocument(node, { onWarning: extras.onWarning }));
  const layout = { ...rest, css: sheetsOf(css, []) };
  const painted = await runJob(
    fonts,
    extras,
    inner,
    (plan, images) => inner.beginPaint(main, { ...layout, images }, plan),
    isPainted,
  );

  return new PaintTreeView(painted.tree(), painted);
}
