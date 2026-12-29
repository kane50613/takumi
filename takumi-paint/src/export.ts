export type { TakumiWarning } from "@takumi-rs/bindings-js";
import type { CssInput, Node } from "@takumi-rs/helpers";
import {
  type DocumentInput,
  type DocumentOptions,
  type JsonSource,
  lazy,
  needsArgs,
  Prepared,
  type PrepareImagesInput,
  prepareSource,
  readSource,
  renderPrepared,
  resolveNode,
  sheetsOf,
  splitExtras,
  type SourceExtras,
  warnUnknownOptions,
  type WithPromisedFonts,
  WasmModule,
  WasmRenderer,
} from "@takumi-rs/bindings-js";
import initWasm, {
  type InitInput,
  type InitOutput,
  initSync as initWasmSync,
  Painter as PainterInternal,
  type RegisteredFamily,
  type RendererOptions,
  type SyncInitInput,
} from "../pkg/takumi_paint_wasm";
import { optionNames } from "./options";
import { type PaintTree, PaintTreeView } from "./tree";

export type { FontLoader, ImagesInput, PrepareImagesInput } from "@takumi-rs/bindings-js";
export type {
  DefaultFallbacksOptions,
  Fallback,
  FallbackAsset,
  FallbacksLoader,
} from "@takumi-rs/bindings-js";
export { defaultFallbacks, Prepared } from "@takumi-rs/bindings-js";
export type {
  BlendMode,
  CacheMode,
  CacheOptions,
  ColorStop,
  CornerRadii,
  ElementInfo,
  Filter,
  FontCacheOptions,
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
export type PaintOptions = DocumentOptions & {
  /** Canvas width in device pixels. Omit to size the canvas to the content. */
  width?: number;
  /** Canvas height in device pixels. Omit to size the canvas to the content. */
  height?: number;
  /** Device pixels per CSS px; scales every CSS length. @default 1 */
  devicePixelRatio?: number;
  /**
   * The scheme `prefers-color-scheme` matches, and the one `light-dark()` picks on elements
   * whose `color-scheme` lists it.
   * @default "light"
   */
  colorScheme?: "light" | "dark";
};

/** Options for {@link Painter.prepare}: everything {@link PaintOptions} lays out with. */
export type PrepareOptions = Omit<PaintOptions, "images"> & {
  /** Images to use as they are, and how to fetch the rest the document draws. */
  images?: PrepareImagesInput;
};

/** A document {@link Painter.prepare} readied, with its fonts and images loaded. */
export type PreparedSource = Prepared<
  Node | string | JsonSource,
  Omit<PaintOptions, keyof SourceExtras | "jsx" | "css"> & {
    css?: CssInput[];
  }
>;

const wasm = new WasmModule<InitInput, SyncInitInput, InitOutput>(initWasm, initWasmSync);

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

  /** Reads what a node tree, JSX, or HTML needs under `options`, then loads its font subsets and fetches its images. */
  prepare(
    node: NodeInput,
    options: WithPromisedFonts<PrepareOptions> = {},
  ): Promise<PreparedSource> {
    warnUnknownOptions("prepare", options, optionNames);

    return this.read(node, options, prepareSource);
  }

  /** Lays out a node tree, JSX, an HTML string, or a prepared document and returns what painting it would draw. */
  paint(
    document: PreparedSource,
    options?: Pick<PaintOptions, "signal" | "onWarning">,
  ): Promise<PaintTree>;
  paint(node: NodeInput, options?: WithPromisedFonts<PaintOptions>): Promise<PaintTree>;
  async paint(
    node: PreparedSource | NodeInput,
    options: WithPromisedFonts<PaintOptions> = {},
  ): Promise<PaintTree> {
    warnUnknownOptions("paint", options, optionNames);

    const prepared = node instanceof Prepared ? node : await this.read(node, options, readSource);
    const { inner, fonts } = await this.ready();
    const painted = await renderPrepared(
      fonts,
      prepared,
      { signal: options.signal, onWarning: options.onWarning },
      (native, opts) => inner.paint(native, opts),
    );

    return new PaintTreeView(painted.tree(), painted);
  }

  private async read(
    node: NodeInput,
    options: WithPromisedFonts<PrepareOptions | PaintOptions>,
    collect: typeof prepareSource,
  ): Promise<PreparedSource> {
    const { inner, fonts } = await this.ready(options);
    const {
      extras,
      layout: { css, jsx, ...rest },
    } = splitExtras(options);
    const main = await resolveNode(node, { ...jsx, onWarning: extras.onWarning });
    const layout = { ...rest, css: sheetsOf(css, main.css) };

    return collect(fonts, main.node, layout, extras, (request) =>
      inner.needs(main.node, ...needsArgs(layout, request)),
    );
  }
}

const shared = lazy(() => new Painter());

/** Prepares with a lazily created shared {@link Painter}. */
export function prepare(
  node: NodeInput,
  options?: WithPromisedFonts<PrepareOptions>,
): Promise<PreparedSource> {
  return shared().prepare(node, options);
}

/** Paints with a lazily created shared {@link Painter}. */
export function paint(
  document: PreparedSource,
  options?: Pick<PaintOptions, "signal" | "onWarning">,
): Promise<PaintTree>;
export function paint(
  node: NodeInput,
  options?: WithPromisedFonts<PaintOptions>,
): Promise<PaintTree>;
export function paint(
  node: PreparedSource | NodeInput,
  options?: WithPromisedFonts<PaintOptions>,
): Promise<PaintTree> {
  return node instanceof Prepared ? shared().paint(node, options) : shared().paint(node, options);
}
