import type {
  CacheStats,
  CssInput,
  FontCacheOptions,
  Node,
  RendererOptions,
} from "@takumi-rs/helpers";
import type {
  Font,
  FontScope,
  ImageSource,
  ListedFont,
  PdfRect,
  RegisteredFamily,
  RenderNeeds as AllNeeds,
} from "@takumi-rs/bindings-js";
import type { MeasuredSize, MeasureOptions as PublicMeasure, RenderOptions } from "../src/export";

export type { CacheMode, CacheOptions } from "@takumi-rs/helpers";
export type { FontCacheOptions, MeasuredSize, RegisteredFamily, RendererOptions };

export type PdfOutput = { data: Uint8Array<ArrayBuffer>; pageCount: number; rects: PdfRect[] };
export type RenderNeeds = Omit<AllNeeds, "fontFiles" | "loadedFontFiles">;

/** A band on a page: a node tree, or `false` for none. */
type Band = Node | string | false;

/** What some pages draw instead of the document's own bands. A field left out falls through. */
export type PageOverride = { header?: Band; footer?: Band };

/** Overrides keyed by the pages they cover. `first` and `last` win over `odd` and `even`. */
export type PageRules = Partial<Record<"first" | "last" | "odd" | "even", PageOverride>>;

/** Every field the members of the union `T` have, optional and with the types any of them gives it. */
type Merged<T> = {
  [K in T extends unknown ? keyof T : never]?: T extends { [P in K]?: infer V } ? V : never;
};

/** What a call hands the binding in place of its documents, fonts, images and sheets. */
type Resolved = {
  images?: ImageSource[];
  css?: CssInput[];
  /** @internal The fonts the render lists and the ones that failed to load. */
  fontScope?: FontScope;
};

/** The fields of a call's options that JavaScript reads itself. */
type Handled =
  | keyof Resolved
  | "fonts"
  | "jsx"
  | "loadFallbacks"
  | "onLayout"
  | "onWarning"
  | "signal";

export type PdfRenderOptions = Omit<
  Merged<RenderOptions>,
  Handled | "header" | "footer" | "pages"
> &
  Resolved & { header?: Band; footer?: Band; pages?: PageRules };

export type MeasureOptions = Omit<Merged<PublicMeasure>, Handled> & Resolved;
