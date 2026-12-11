import type {
  CacheMode,
  CacheKindStats,
  CacheMemoryStats,
  CacheOptions,
  CacheStats,
  CssInput,
  Node,
  RendererOptions,
} from "@takumi-rs/helpers";
import type { Properties } from "csstype";

export {
  ContainerNode,
  ImageNode,
  Node,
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
  RendererOptions,
};

export type ByteBuf = Uint8Array | ArrayBuffer | Buffer;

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
export type { CssInput };

/** Output format for static images. */
export type OutputFormat = "png" | "jpeg" | "webp" | "ico" | "raw";

/** Output format for animated images. */
export type AnimationOutputFormat = "webp" | "apng" | "gif";

/**
 * Gradient dithering algorithm.
 *
 * `"floyd-steinberg"` is a deprecated alias of `"ordered-bayer"`; it will be
 * removed in v3.
 */
export type DitheringAlgorithm = "none" | "ordered-bayer" | "floyd-steinberg";

/** Cache policy for a decoded image. Defaults to `"auto"`. */
export type ImageCacheMode = "auto" | "none";

/** @internal The fonts one render sees, by the keys of its `fonts` list in order and the `@font-face` files and optional fonts that failed to load. */
type FontScope = {
  listed?: string[];
  failed?: string[];
};

export type RenderOptions = {
  /**
   * The width of the image. If not provided, the width will be automatically calculated based on the content.
   */
  width?: number;
  /**
   * The height of the image. If not provided, the height will be automatically calculated based on the content.
   */
  height?: number;
  /**
   * The format of the image.
   * @default "png"
   */
  format?: OutputFormat;
  /**
   * The quality of lossy formats (0-100). For JPEG; on wasm, WebP is always
   * lossless so this is ignored for WebP.
   */
  quality?: number;
  /**
   * Encode WebP losslessly. On wasm, WebP is always lossless, so this is
   * accepted for parity with the native backend but has no effect.
   */
  lossless?: boolean;
  /**
   * Images keyed by `src`, each carrying raw bytes. Provided up front and used
   * in place of fetching external `src` URLs during rendering.
   */
  images?: ImageSource[];
  /** The image `src` each grapheme cluster draws as, in place of its glyphs, resolved as an `<img>`'s `src` is. */
  graphemeImages?: Record<string, string>;
  /**
   * CSS to apply before rendering: stylesheet text, or a rule written as an
   * object.
   */
  css?: CssInput[];
  /**
   * @deprecated Use `css` instead. Will be removed in v3.
   */
  stylesheets?: string[];
  /**
   * @deprecated Use a `{ keyframes, steps }` entry in `css` instead. Will be removed in v3.
   */
  keyframes?: Keyframes;
  /**
   * Whether to draw debug borders.
   */
  drawDebugBorder?: boolean;
  /**
   * Defines the ratio resolution of the image to the physical pixels.
   * @default 1.0
   */
  devicePixelRatio?: number;
  /**
   * The animation timeline time in milliseconds.
   */
  timeMs?: number;
  /**
   * Dithers gradient fills before they quantize to 8-bit.
   * @default "none"
   */
  dithering?: DitheringAlgorithm;
  /**
   * Per-render font stack: ordered family names used as the fallback chain.
   * Defaults to all registered families in registration order.
   */
  fontFamilies?: string[];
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
};

/**
 * SVG is a vector format, so the raster-only knobs do not apply.
 */
export type SvgRenderOptions = Omit<
  RenderOptions,
  "format" | "quality" | "lossless" | "drawDebugBorder" | "devicePixelRatio" | "dithering"
>;

export type RenderAnimationOptions = {
  scenes: AnimationScene[];
  width: number;
  height: number;
  format?: AnimationOutputFormat;
  /**
   * The quality of lossy WebP (0-100). Ignored for APNG and GIF; on wasm, WebP
   * is always lossless so this is ignored for WebP too.
   */
  quality?: number;
  /**
   * Encode WebP losslessly. On wasm, animated WebP is always lossless, so this
   * is accepted for parity with the native backend but has no effect.
   */
  lossless?: boolean;
  /**
   * Images keyed by `src`, each carrying raw bytes. Provided up front and used
   * in place of fetching external `src` URLs during rendering.
   */
  images?: ImageSource[];
  /** The image `src` each grapheme cluster draws as, in place of its glyphs, resolved as an `<img>`'s `src` is. */
  graphemeImages?: Record<string, string>;
  drawDebugBorder?: boolean;
  /**
   * CSS to apply before rendering: stylesheet text, or a rule written as an
   * object.
   */
  css?: CssInput[];
  /**
   * @deprecated Use `css` instead. Will be removed in v3.
   */
  stylesheets?: string[];
  /**
   * @deprecated Use a `{ keyframes, steps }` entry in `css` instead. Will be removed in v3.
   */
  keyframes?: Keyframes;
  /**
   * Defines the ratio resolution of the image to the physical pixels.
   * @default 1.0
   */
  devicePixelRatio?: number;
  /**
   * Frames per second for timeline sampling.
   */
  fps: number;
  /**
   * Per-render font stack: ordered family names used as the fallback chain.
   * Defaults to all registered families in registration order.
   */
  fontFamilies?: string[];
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
};

export type FontDetails = {
  name?: string;
  data: ByteBuf;
  weight?: number;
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
  generic?:
    | "serif"
    | "sans-serif"
    | "monospace"
    | "cursive"
    | "fantasy"
    | "system-ui"
    | "ui-serif"
    | "ui-sans-serif"
    | "ui-monospace"
    | "ui-rounded"
    | "emoji"
    | "math"
    | "fangsong";
};

export type ImageSource = {
  src: string;
  data: ByteBuf;
  /** Cache policy for the decoded image. Defaults to `"auto"`. */
  cache?: ImageCacheMode;
};

export type KeyframeRule = {
  offsets: number[];
  declarations: Record<string, Properties>;
};

export type KeyframesRule = {
  name: string;
  keyframes: KeyframeRule[];
};

export type Font = FontDetails | ByteBuf;

/** A font of a render's `fonts` list, described before its bytes arrive. */
type ListedFont = Pick<FontDetails, "name" | "weight" | "style" | "unicodeRange"> & { key: string };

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

/** A grapheme no font draws, by the presentation font fallback gives it. */
export type Fallback = { type: "emoji"; grapheme: string } | { type: "text"; grapheme: string };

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

export type AnimationScene = {
  node: Node | string | { json: string };
  durationMs: number;
};
