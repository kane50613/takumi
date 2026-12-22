import { codedError } from "./error";
import type { FetchOptions } from "./fetch";
import { defaultStore } from "./fetch/store";
import { fontFromUrl, type GenericFontFamily } from "./fonts";
import type { CacheMode, RgbaImage } from "./types";
import type { JsonSource } from "./node-source";
import type { JobExtras, JobFont } from "./job";
import { unicodeRangeOf } from "./unicode-range";

/**
 * Shared wrapper primitives for the `@takumi-rs/core` (napi) and `@takumi-rs/wasm` renderer
 * bindings. Both backends compose their public `Renderer` from these so the two surfaces cannot
 * drift: the font/image loader shapes, the output-format options, and the font-registration state
 * machine live here once. The concrete `Font`/`ImageSource`/`ByteBuf`/`RegisteredFamily` shapes
 * mirror each backend's generated types field-for-field; the register callback wiring in each
 * backend fails to compile if they diverge.
 */

type Awaitable<T> = T | Promise<T>;

/**
 * Font byte payloads accepted across environments.
 *
 * @internal
 */
export type ByteBuf = Uint8Array | ArrayBuffer | Buffer;

/** A font descriptor, matching each backend's generated `FontDetails`. */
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
  /**
   * CSS generic family keyword this font resolves for, so stacks ending in e.g.
   * `monospace` reach it without naming the family.
   */
  generic?: GenericFontFamily;
};

/** A registered font, either detailed or raw bytes. */
export type Font = FontDetails | ByteBuf;

/**
 * An image source with its URL and its encoded bytes or raw RGBA pixels, matching each backend's
 * generated `ImageSource`.
 */
export type ImageSource = {
  src: string;
  data: ByteBuf | RgbaImage;
  cache?: CacheMode;
};

/**
 * A font family produced by `registerFont`. Only `name` is read here; backends keep the full type.
 *
 * @internal
 */
export type RegisteredFamilyLike = { name: string };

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
      } & ({ key: string } | { name: string }));

/** @internal */
export type ImageLoader = Omit<ImageSource, "data"> & {
  data: ImageSource["data"] | (() => ImageSource["data"] | Promise<ImageSource["data"]>);
};

/** Images for a render: pre-fetched entries, or a group with a decode-cache default. */
export type ImagesInput =
  | ImageLoader[]
  | {
      /** Pre-fetched entries, same as the array form. */
      sources?: ImageLoader[];
      /** Decode-cache default for every image this render; a source's own `cache` wins. */
      cache?: NonNullable<ImageLoader["cache"]>;
    };

/**
 * Output format. Format-specific options live on the variant that supports them, so `quality`
 * cannot be paired with PNG/ICO/raw, and `lossless` is WebP-only. On native (`@takumi-rs/core`),
 * WebP honors both — `lossless` takes precedence over `quality`, and omitting both encodes
 * losslessly. On wasm (`@takumi-rs/wasm`) WebP is always lossless: `lossless` is effectively always
 * on and `quality` is ignored for WebP (lossy WebP is native-only).
 * @internal
 */
export type OutputFormatOptions =
  | { format?: "png" }
  | { format: "jpeg"; quality?: number }
  | { format: "webp"; quality?: number; lossless?: boolean }
  | { format: "ico" }
  | { format: "raw" };

/**
 * Animation output format. `quality` and `lossless` are WebP-only. On native, `lossless` takes
 * precedence over `quality` and omitting both encodes losslessly; on wasm animated WebP is always
 * lossless and `quality` is ignored.
 * @internal
 */
export type AnimationOutputFormatOptions =
  | { format?: "webp"; quality?: number; lossless?: boolean }
  | { format: "apng" }
  | { format: "gif" };

/** The wrapper-managed extras every render entry point accepts on top of the binding options. */
type RenderExtras = Omit<JobExtras, "fontFamilies" | "graphemeImages">;

/**
 * The binding options the wrapper sets for a render, which its public options leave out.
 *
 * @internal
 */
export type WrapperOptions = "images";

/**
 * Public `render`/`measure` options for a backend whose binding options are {@link TInternal}.
 *
 * @internal
 */
export type BackendRenderOptions<TInternal> = Omit<
  TInternal,
  WrapperOptions | "format" | "quality" | "lossless"
> &
  OutputFormatOptions &
  RenderExtras;

/** An animation's scenes and options, besides what a render loads, for a backend whose binding options are {@link TInternal}. */
type AnimationLayout<TInternal extends { scenes: { node: unknown }[] }> = Omit<
  TInternal,
  WrapperOptions | "format" | "quality" | "lossless" | "scenes"
> & {
  /** The scenes to render in order, each a node tree or HTML markup. */
  scenes: (Omit<TInternal["scenes"][number], "node"> & {
    node: Exclude<TInternal["scenes"][number]["node"], JsonSource>;
  })[];
} & AnimationOutputFormatOptions;

/**
 * Public `renderAnimation` options for a backend whose binding options are {@link TInternal}.
 *
 * @internal
 */
export type BackendAnimationOptions<TInternal extends { scenes: { node: unknown }[] }> =
  AnimationLayout<TInternal> & RenderExtras;

/**
 * Public `renderSvg` options for a backend whose binding options are {@link TInternal}.
 *
 * @internal
 */
export type BackendSvgOptions<TInternal> = Omit<TInternal, WrapperOptions> & RenderExtras;

function isBuffer(data: unknown): data is ByteBuf {
  return (
    data instanceof Uint8Array ||
    data instanceof ArrayBuffer ||
    (typeof Buffer !== "undefined" && Buffer.isBuffer(data))
  );
}

// The native binding copies bare ArrayBuffers but passes typed-array views zero-copy.
function isRgbaImage(data: ByteBuf | RgbaImage): data is RgbaImage {
  return "width" in data && "height" in data && "data" in data;
}

function asView(data: ByteBuf): Uint8Array {
  return data instanceof ArrayBuffer ? new Uint8Array(data) : data;
}

/**
 * What `font` says over its file's own descriptors, as a job's plan takes it.
 *
 * @internal
 */
export function fontOptionsOf(font: Exclude<FontLoader, string>): NonNullable<JobFont["options"]> {
  if (isBuffer(font)) {
    return {};
  }

  const { name, weight, style, generic } = font;
  const unicodeRange = unicodeRangeOf(font);

  return {
    ...(name === undefined ? {} : { name }),
    ...(weight === undefined ? {} : { weight }),
    ...(style === undefined ? {} : { style }),
    ...(unicodeRange.length > 0 ? { unicodeRange } : {}),
    ...(generic === undefined ? {} : { generic }),
  };
}

/**
 * The bytes of `font`, which a {@link FontBackend} receives loaded.
 *
 * @internal
 */
export function fontBytesOf(font: Font): Uint8Array {
  return asView(isBuffer(font) ? font : font.data);
}

function extractFontBuffer(font: Exclude<FontLoader, string>) {
  if (isBuffer(font)) {
    return font;
  }

  if (typeof font.data !== "function") {
    return font.data;
  }

  return font.data();
}

/** `font` with a URL string turned into a loader that downloads it with `fetch`. */
const toLoader = (font: FontLoader, fetch?: FetchOptions): Exclude<FontLoader, string> =>
  typeof font === "string" ? fontFromUrl(font, fetch) : font;

function createFontKey(font: Exclude<FontLoader, string>): string | ByteBuf {
  if (isBuffer(font)) {
    return font;
  }

  if ("key" in font && font.key) {
    return font.key;
  }

  if (typeof font.data === "function") {
    return faceKey(font);
  }

  return font.data;
}

/** The face descriptors `font` registers under, which a key must include to keep each face. */
function faceKey(font: Exclude<FontLoader, string | ByteBuf>): string {
  const ranges = unicodeRangeOf(font)
    .map(([start, end]) => `${start}-${end}`)
    .join(",");

  return [font.name ?? "", font.weight ?? "", font.style ?? "", ranges, font.generic ?? ""].join(
    ":",
  );
}

/** Resolves constructor fonts in parallel, preserving fallback order and the first face for each key. */
export async function resolveFontLoaders(fonts: readonly FontLoader[]): Promise<FontLoader[]> {
  const seen = new Set<string>();
  const loaded = await Promise.allSettled(
    fonts.map(async (font) => {
      const loader = toLoader(font);
      const key = createFontKey(loader);

      if (typeof key !== "string") {
        return loader;
      }

      if (seen.has(key)) {
        return;
      }

      seen.add(key);

      const data = await extractFontBuffer(loader);

      return { ...loader, key, data };
    }),
  );
  const resolved: FontLoader[] = [];

  for (const result of loaded) {
    if (result.status === "rejected") {
      throw codedError(result.reason);
    }

    if (result.value) {
      resolved.push(result.value);
    }
  }

  return resolved;
}

/**
 * Normalize an {@link ImagesInput} into concrete, deduped {@link ImageSource} entries.
 *
 * @internal
 */
export async function resolveImageLoaders(images: ImagesInput): Promise<ImageSource[]> {
  const { sources = [], cache } = Array.isArray(images) ? { sources: images } : images;
  const bySrc = new Map(sources.map((image) => [image.src, image]));

  return Promise.all(
    [...bySrc.values()].map(async ({ src, data, cache: own }) => {
      const resolved = typeof data === "function" ? await data() : data;

      return {
        src,
        data: isRgbaImage(resolved)
          ? {
              width: resolved.width,
              height: resolved.height,
              data: asView(resolved.data),
              premultiplied: resolved.premultiplied,
            }
          : asView(resolved),
        cache: own ?? cache,
      };
    }),
  );
}

/**
 * What a {@link FontRegistry} needs from a backend to register fonts for good.
 *
 * @internal
 */
export type FontBackend<TFamily extends RegisteredFamilyLike> = {
  /** Registers a font under `key`; it is never evicted. */
  registerFont(font: Font, key: string): Awaitable<TFamily[]>;
  /** The families a registration under `key` added while the backend holds its file, which `pin` keeps for good. */
  cachedFonts(key: string, pin: boolean): TFamily[] | null | undefined;
};

/**
 * The store a render's downloads go through. A caller's own `fetch` may send its credentials, so
 * its downloads skip the store the renderers share.
 *
 * @internal
 */
export function downloadStore(
  fetch: FetchOptions["fetch"],
): ReturnType<typeof defaultStore> | null {
  return fetch === undefined ? defaultStore() : null;
}

/**
 * A 53-bit hash of `bytes` with their length, after
 * [cyrb53](https://github.com/bryc/code/blob/master/jshash/experimental/cyrb53.js).
 */
function hashBytes(bytes: Uint8Array): string {
  let h1 = 0xdeadbeef;
  let h2 = 0x41c6ce57;

  for (let index = 0; index < bytes.length; index++) {
    const byte = bytes[index] ?? 0;

    h1 = Math.imul(h1 ^ byte, 2654435761);
    h2 = Math.imul(h2 ^ byte, 1597334677);
  }

  h1 = Math.imul(h1 ^ (h1 >>> 16), 2246822507);
  h1 ^= Math.imul(h2 ^ (h2 >>> 13), 3266489909);
  h2 = Math.imul(h2 ^ (h2 >>> 16), 2246822507);
  h2 ^= Math.imul(h1 ^ (h1 >>> 13), 3266489909);

  return `${bytes.length}:${(4294967296 * (2097151 & h2) + (h1 >>> 0)).toString(36)}`;
}

/**
 * The keys fonts register under, and their bytes, shared by every backend. `registerFont` keeps a
 * font for good, and a render's job loads the fonts it reaches by the keys this gives.
 *
 * @internal
 */
export class FontRegistry<TFamily extends RegisteredFamilyLike> {
  private readonly loading = new Map<string, Promise<TFamily[]>>();
  /**
   * The bytes of the fonts renders are loading, by loader. A loader carries its render's `fetch`
   * and `allowUrl`, so two renders share a download only when they share the loader.
   */
  private readonly fetching = new WeakMap<object, Promise<Uint8Array>>();
  /** A key for each buffer passed as a font, by its bytes, since the backend only takes string keys. */
  private readonly bufferKeys = new WeakMap<ByteBuf, string>();

  constructor(private readonly backend: FontBackend<TFamily>) {}

  /** Registers one font for good unless the backend still holds it, which it then keeps for good. */
  async register(font: FontLoader): Promise<TFamily[]> {
    const loader = toLoader(font);
    const key = this.keyOf(loader);
    const held = this.backend.cachedFonts(key, true);

    if (held) {
      return held;
    }

    const pending = this.loading.get(key);

    if (pending) {
      return pending.then(() => this.register(loader));
    }

    const load = Promise.resolve(extractFontBuffer(loader))
      .then((data) => {
        const view = asView(data);

        return this.backend.registerFont(isBuffer(loader) ? view : { ...loader, data: view }, key);
      })
      .catch((error: unknown) => {
        throw codedError(error);
      })
      .finally(() => this.loading.delete(key));

    this.loading.set(key, load);

    return load;
  }

  /** `font` described for a job's plan. */
  describe(font: Exclude<FontLoader, string>): JobFont {
    const key = this.keyOf(font);

    if (isBuffer(font)) {
      return { key };
    }

    const { cache, optional } = font;

    return {
      key,
      options: fontOptionsOf(font),
      ...(cache === "none" ? { transient: true } : {}),
      ...(optional ? { optional } : {}),
    };
  }

  /** Whether a render goes on without `font` when it fails. */
  isOptional(font: Exclude<FontLoader, string>): boolean {
    return !isBuffer(font) && font.optional === true;
  }

  /** The bytes of `font`, loaded once however many renders ask for the same loader at the same time. */
  bytes(font: Exclude<FontLoader, string>): Promise<Uint8Array> {
    const pending = this.fetching.get(font);

    if (pending) {
      return pending;
    }

    const load = Promise.resolve(extractFontBuffer(font))
      .then(asView)
      .finally(() => this.fetching.delete(font));

    this.fetching.set(font, load);

    return load;
  }

  /** `fonts` as loaders, each URL string downloading with `fetch` as the render's other downloads do. */
  loaders(fonts: FontLoader[], fetch: FetchOptions): Exclude<FontLoader, string>[] {
    return fonts.map((font) => toLoader(font, fetch));
  }

  private keyOf(loader: Exclude<FontLoader, string>) {
    const key = createFontKey(loader);

    if (typeof key === "string") {
      return key;
    }

    const buffer = this.bufferKeyOf(key);

    return isBuffer(loader) ? buffer : `${buffer}:${faceKey(loader)}`;
  }

  private bufferKeyOf(buffer: ByteBuf) {
    const known = this.bufferKeys.get(buffer);

    if (known) {
      return known;
    }

    const assigned = `buffer:${hashBytes(asView(buffer))}`;

    this.bufferKeys.set(buffer, assigned);

    return assigned;
  }
}
