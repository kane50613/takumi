import type {
  CacheMode,
  CacheKindStats,
  CacheMemoryStats,
  CacheOptions,
  CacheStats,
  CssInput,
  GenericFontFamily,
  Node,
  RendererOptions,
} from "@takumi-rs/helpers";
import type { Properties } from "csstype";

export type {
  ContainerNode,
  ImageNode,
  NodeMetadata,
  RgbaImage,
  TextNode,
} from "@takumi-rs/helpers";

export type {
  CacheMode,
  CacheKindStats,
  CacheMemoryStats,
  CacheOptions,
  CacheStats,
  CssInput,
  Node,
  RendererOptions,
};

export type ByteBuf = Uint8Array | ArrayBuffer | Buffer;

export interface FontDetails {
  /**
   * The name of the font. If not provided, the name in the font file will be used.
   */
  name?: string;
  /**
   * The font data.
   */
  data: ByteBuf;
  /**
   * The weight of the font. If not provided, the weight in the font file will be used.
   */
  weight?: number;
  /**
   * The style of the font. If not provided, the style in the font file will be used.
   */
  style?: "normal" | "italic" | "oblique" | `oblique ${number}deg` | (string & {});
  /**
   * Inclusive codepoint ranges the font serves, as `@font-face` `unicode-range`. Register each
   * subset of a family under the same `name` with its own ranges.
   */
  unicodeRange?: [number, number][];
  /** @deprecated Register under `name` with `unicodeRange` instead. */
  subsetOf?: string;
  /** @deprecated Ignored; `unicodeRange` decides which subset serves a codepoint. */
  subsetRank?: number;
  /**
   * CSS generic family keyword this font resolves for, so stacks ending in e.g.
   * `monospace` reach it without naming the family.
   */
  generic?: GenericFontFamily;
}

export type Font = FontDetails | ByteBuf;

/** A font of a render's `fonts` list, described before its bytes arrive. */
type ListedFont = Pick<FontDetails, "name" | "weight" | "style" | "unicodeRange"> & { key: string };

/** @deprecated Use a `{ keyframes, steps }` entry in `css` instead. Will be removed in v3. */
export type KeyframesMap = Record<string, Record<string, Properties>>;
/** @deprecated Use a `{ keyframes, steps }` entry in `css` instead. Will be removed in v3. */
export type KeyframesRuleList = {
  name: string;
  keyframes: {
    offsets: number[];
    declarations: Record<string, Properties>;
  }[];
}[];
/** @deprecated Use a `{ keyframes, steps }` entry in `css` instead. Will be removed in v3. */
export type Keyframes = KeyframesMap | KeyframesRuleList;

/** Output format for animated images. */
export type AnimationOutputFormat = "webp" | "apng" | "gif";

export type DitheringAlgorithm = "none" | "ordered-bayer" | "floyd-steinberg";

/** Cache policy for a decoded image. Defaults to `"auto"`. */
export type ImageCacheMode = "auto" | "none";

/** An image source with its URL and raw data. */
export interface ImageSource {
  /** The source URL of the image. */
  src: string;
  /** The raw image data (Uint8Array or ArrayBuffer). */
  data: Uint8Array | ArrayBuffer;
  /** Cache policy for the decoded image. Defaults to `"auto"`. */
  cache?: ImageCacheMode;
}

/** Output format for static images. */
export type OutputFormat = "webp" | "png" | "jpeg" | "ico" | "raw";

/** @internal The fonts one render sees, by the keys of its `fonts` list in order and the `@font-face` files and optional fonts that failed to load. */
type FontScope = {
  listed?: Array<string>;
  failed?: Array<string>;
};

/** Options for rendering an image. */
export interface RenderOptions {
  /** The width of the image. If not provided, the width will be automatically calculated based on the content. */
  width?: number;
  /** The height of the image. If not provided, the height will be automatically calculated based on the content. */
  height?: number;
  /** The format of the image. */
  format?: OutputFormat;
  /**
   * The quality of lossy formats (0-100). Wasm always encodes WebP losslessly.
   */
  quality?: number;
  /**
   * Encode WebP losslessly. Defaults to lossless when neither `quality` nor
   * `lossless` is given.
   */
  lossless?: boolean;
  /** Whether to draw debug borders. */
  drawDebugBorder?: boolean;
  /** Images keyed by `src`, each carrying raw bytes. */
  images?: Array<ImageSource>;
  /** The image `src` each grapheme cluster draws as, in place of its glyphs, resolved as an `<img>`'s `src` is. */
  graphemeImages?: Record<string, string>;
  /**
   * CSS to apply before rendering: stylesheet text, or a rule written as an
   * object.
   */
  css?: CssInput[];
  /** @deprecated Use `css` instead. Will be removed in v3. */
  stylesheets?: Array<string>;
  /** @deprecated Use a `{ keyframes, steps }` entry in `css` instead. Will be removed in v3. */
  keyframes?: Keyframes;
  /**
   * The device pixel ratio.
   * @default 1.0
   */
  devicePixelRatio?: number;
  /** The animation timeline time in milliseconds. */
  timeMs?: number;
  /** Dithers gradient fills before they quantize to 8-bit. */
  dithering?: DitheringAlgorithm;
  /**
   * Per-render font stack: ordered family names used as the fallback chain.
   * Defaults to all registered families in registration order.
   */
  fontFamilies?: Array<string>;
  /** @internal The fonts the render lists and the ones that failed to load. */
  fontScope?: FontScope;
  /** Default BCP-47 language applied to the root, inherited by nodes without their own lang. */
  lang?: string;
  /**
   * The scheme `prefers-color-scheme` matches, and the one `light-dark()` picks on elements
   * whose `color-scheme` lists it.
   * @default "light"
   */
  colorScheme?: "light" | "dark";
}

export interface SvgRenderOptions extends Omit<
  RenderOptions,
  "format" | "quality" | "lossless" | "drawDebugBorder" | "devicePixelRatio" | "dithering"
> {}

export interface RenderAnimationOptions extends Omit<
  RenderOptions,
  "format" | "timeMs" | "dithering"
> {
  scenes: { node: Node | string | { json: string }; durationMs: number }[];
  width: number;
  height: number;
  fps: number;
  format?: AnimationOutputFormat;
}

/**
 * The options of `takumi-pdf`, which checks them before they get here.
 *
 * @internal
 */
export type PdfOptions = Record<string, unknown>;

export type RegisteredFace = {
  weight: number;
  style: string;
  width: number;
  index: number;
};

export type RegisteredFamily = {
  name: string;
  faces: RegisteredFace[];
};

export type MeasuredTextRun = {
  text: string;
  x: number;
  y: number;
  width: number;
  height: number;
};

export type MeasuredNode = {
  width: number;
  height: number;
  transform: [number, number, number, number, number, number];
  children: MeasuredNode[];
  runs: MeasuredTextRun[];
};

/** The images a node tree looks up by URL and the listed fonts the render loads, read after the cascade. */
export type RenderNeeds = {
  /** The URLs of image elements and computed background, mask, and list marker images, except `data:` URIs and inline SVG, sorted. */
  images: string[];
  /** The ids of the listed fonts the render loads, sorted. */
  fonts: number[];
  /** The `@font-face` file URLs the render loads, sorted. */
  fontFiles: string[];
  /** The URLs of the loaded `@font-face` files the render draws with, sorted. */
  loadedFontFiles: string[];
  /** The characters no font in their fallback chain draws, each once in document order. */
  missingCharacters: string[];
  /** The graphemes holding a missing character, each once in document order. */
  fallbacks: Fallback[];
  /** The families `font-family` or `fontFamilies` names that no font provides, each once. */
  unresolvedFamilies: string[];
  /** The declarations and at-rules the style parser dropped, each once. */
  ignoredDeclarations: IgnoredDeclaration[];
};

/** A declaration or at-rule the style parser dropped. */
export type IgnoredDeclaration = {
  /** The property as written, or the at-rule's name with its `@`. */
  property: string;
  /** The value as written, or the at-rule's prelude. */
  value: string;
  /** Why it was dropped. */
  reason: "unknown-property" | "invalid-value" | "unknown-at-rule";
  /** Where it was written. */
  origin: "style-attribute" | "style-sheet" | "style-object";
};

export type Fallback = { type: "emoji"; grapheme: string } | { type: "text"; grapheme: string };

/** One fragment's border box in points from the top left of its output page. */
export type PdfRect = {
  id: string;
  page: number;
  x: number;
  y: number;
  width: number;
  height: number;
};
