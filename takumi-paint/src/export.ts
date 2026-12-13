import {
  type CssInput,
  type DocumentInput,
  type FallbacksLoader,
  type FontLoader,
  type JsonSource,
  lazy,
  type RenderImagesInput,
  resolveDocument,
  runJob,
  sheetsOf,
  splitExtras,
  toNativeSource,
  WasmModule,
  WasmRenderer,
} from "@takumi-rs/bindings-js";
import initWasm, {
  type InitInput,
  type InitOutput,
  initSync as initWasmSync,
  Painter as PainterInternal,
  RenderedPaint,
  type RegisteredFamily,
  type RendererOptions,
  type SyncInitInput,
} from "../pkg/takumi_paint_wasm";
import { type PaintTree, PaintTreeView } from "./tree";

export type { FontLoader, RenderImagesInput } from "@takumi-rs/bindings-js";
export type {
  DefaultFallbacksOptions,
  Fallback,
  FallbackAsset,
  FallbacksLoader,
} from "@takumi-rs/bindings-js";
export { defaultFallbacks } from "@takumi-rs/bindings-js";
export * from "@takumi-rs/bindings-js/tools";
export type {
  BlendMode,
  CacheMode,
  CacheOptions,
  ColorStop,
  CornerRadii,
  ElementInfo,
  Filter,
  Glyph,
  Gradient,
  IgnoredDeclaration,
  ImagePaint,
  ImageSource,
  Matrix,
  Paint,
  Point,
  Rect,
  RegisteredFace,
  RegisteredFamily,
  RendererOptions,
  Rgba,
  Role,
  Sampling,
  Shape,
  Spread,
  Stroke,
} from "../pkg/takumi_paint_wasm";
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
} from "./tree";

/** A document input: a takumi node tree, JSX, or an HTML string. */
export type NodeInput = DocumentInput;

/** Options for {@link Painter.paint}. */
export type PaintOptions = {
  /** Canvas width in device pixels. Omit to size the canvas to the content. */
  width?: number;
  /** Canvas height in device pixels. Omit to size the canvas to the content. */
  height?: number;
  /** Device pixels per CSS px; scales every CSS length. @default 1 */
  devicePixelRatio?: number;
  /** Fonts to register before layout, deduped against earlier registrations. */
  fonts?: FontLoader[];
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
  /** Stops the paint before it reads the document. */
  signal?: AbortSignal;
};

/** What the wasm side reads `input` as: HTML as written, a tree as JSON when it can, or JSX rendered. */
async function resolveNode(input: NodeInput): Promise<unknown> {
  return toNativeSource(await resolveDocument(input));
}

const wasm = new WasmModule(initWasm, initWasmSync);

/** Loads the wasm module for `takumi-paint/no-init`. The other entries load it automatically. */
export default function init(source: {
  module_or_path: InitInput | Promise<InitInput>;
}): Promise<InitOutput> {
  return wasm.init(source);
}

/** Loads the wasm module from its bytes or a compiled `WebAssembly.Module`. */
export function initSync(source: { module: SyncInitInput }): InitOutput {
  return wasm.initSync(source);
}

export class Painter extends WasmRenderer<RegisteredFamily, PainterInternal> {
  constructor(options?: RendererOptions) {
    super(wasm, () => new PainterInternal(options));
  }

  /** Lays out a node tree, JSX, or an HTML string and returns what painting it would draw. */
  async paint(node: NodeInput, options: PaintOptions = {}): Promise<PaintTree> {
    const { inner, fonts } = await this.ready();
    const {
      extras,
      layout: { css, ...rest },
    } = splitExtras(options);
    const main = await resolveNode(node);
    const layout = { ...rest, css: sheetsOf(css, []) };
    const { output: painted } = await runJob(
      fonts,
      extras,
      inner,
      (plan, images) => inner.begin(main, { ...layout, images }, plan),
      isPainted,
    );

    return new PaintTreeView(painted.tree(), painted);
  }
}

/** Whether `output` is a painted tree. */
function isPainted(output: unknown): output is RenderedPaint {
  return output instanceof RenderedPaint;
}

const shared = lazy(() => new Painter());

/** Paints with a lazily created shared {@link Painter}. */
export function paint(node: NodeInput, options?: PaintOptions): Promise<PaintTree> {
  return shared().paint(node, options);
}
