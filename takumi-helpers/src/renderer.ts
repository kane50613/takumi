import type { GenericFontFamily } from "./fonts";
import type { CacheMode } from "./types";

export { type FailedImage, fetchImages, fetchImagesSettled } from "./fetch/images";
export { fontFromUrl } from "./fonts";
export { getEmojiUrl } from "./emoji-set";
export { shownUrl } from "./fetch";
export { defaultStore } from "./fetch/store";
export { type EscapedHtml, isEscapedHtml, resolveEscapedHtml } from "./jsx/escaped-html";
export { unicodeRangeOf } from "./unicode-range";
export { warn } from "./warning";

type ByteBuf = Uint8Array | ArrayBuffer | Buffer;

type FontDetails = {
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
  generic?: GenericFontFamily;
};

/** How a render treats a font of its `fonts` list. */
type FontPolicy = {
  /**
   * `"none"` lets the font go once the render that loaded it settles, though a render still uses
   * one the renderer already holds. `registerFont` keeps a font whatever this says.
   * @default "auto"
   */
  cache?: CacheMode;
  /**
   * Lets the render go on without the font when it fails to download or decode, as `@font-face`
   * moves on past a failed `src`. `registerFont` rejects whatever this says.
   * @default false
   */
  optional?: boolean;
};

/**
 * A font to register. Either a URL string (fetched on demand, with name/weight/style read from the
 * file), raw bytes, or a descriptor with a lazy `data()` loader.
 */
export type FontLoader =
  | string
  | ByteBuf
  | (FontDetails & FontPolicy)
  | (Omit<FontDetails, "data"> &
      FontPolicy & {
        data: () => Promise<FontDetails["data"]> | FontDetails["data"];
        /** @deprecated Use `unicodeRange`. */
        ranges?: [number, number][];
      } & ({ key: string } | { name: string }));

/** @internal */
export type ImageLoader = {
  src: string;
  data: ByteBuf | (() => ByteBuf | Promise<ByteBuf>);
  cache?: CacheMode;
};
