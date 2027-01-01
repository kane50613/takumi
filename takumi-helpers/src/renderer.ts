import {
  type CodepointSource,
  fontFromUrl,
  type GenericFontFamily,
  LIST_MARKER_CHARACTERS,
  subsetFonts,
} from "./fonts";
import type { FetchOptions } from "./fetch";
import type { JsonSource as SharedJsonSource } from "./node-source";
import type { CacheMode } from "./types";
import { unicodeRangeOf } from "./unicode-range";

export { type FailedImage, fetchImages, fetchImagesSettled } from "./fetch/images";
export { mayUse, sourceUrlOf } from "./fetch";
export { fontFromUrl } from "./fonts";
export { getEmojiUrl } from "./emoji-set";
export { shownUrl } from "./fetch";
export { defaultStore } from "./fetch/store";
export { DownloadTotal } from "./fetch/total";
export { type JsonSource as SharedJsonSource, toJsonSource, toNativeSource } from "./node-source";
export { presetTag } from "./presets";
export { type EscapedHtml, isEscapedHtml, resolveEscapedHtml } from "./jsx/escaped-html";
export { unicodeRangeOf } from "./unicode-range";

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
 * @deprecated Will be removed in v3.
 */
export type ByteBuf = Uint8Array | ArrayBuffer;

/**
 * A font descriptor, matching each backend's generated `FontDetails`.
 *
 * @internal
 * @deprecated Will be removed in v3.
 */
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
  generic?: GenericFontFamily;
};

/**
 * A registered font, either detailed or raw bytes.
 *
 * @internal
 * @deprecated Will be removed in v3.
 */
export type Font = FontDetails | ByteBuf;

/**
 * Cache policy for a decoded image. Defaults to `"auto"`.
 *
 * @internal
 * @deprecated Use `CacheMode`.
 */
export type ImageCacheMode = CacheMode;

/**
 * An image source with its URL and raw bytes, matching each backend's generated `ImageSource`.
 *
 * @internal
 * @deprecated Will be removed in v3.
 */
export type ImageSource = {
  src: string;
  data: ByteBuf;
  cache?: ImageCacheMode;
};

/**
 * A font family produced by `registerFont`. Only `name` is read here; backends keep the full type.
 *
 * @internal
 */
export type SharedFamily = { name: string };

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
export type SharedFontLoader =
  | string
  | ByteBuf
  | (FontDetails & FontPolicy)
  | (Omit<FontDetails, "data"> &
      FontPolicy & {
        data: () => Promise<FontDetails["data"]> | FontDetails["data"];
        /** @deprecated Use `unicodeRange`. */
        ranges?: [number, number][];
      } & ({ key: string } | { name: string }));

/**
 * @internal
 */
export type SharedImageLoader = Omit<ImageSource, "data"> & {
  data: ImageSource["data"] | (() => ImageSource["data"] | Promise<ImageSource["data"]>);
};

/**
 * Images for a render: pre-fetched entries, or a group with a decode-cache default.
 */
export type SharedImagesInput =
  | SharedImageLoader[]
  | {
      /** Pre-fetched entries, same as the array form. */
      sources?: SharedImageLoader[];
      /** Decode-cache default for every image this render; a source's own `cache` wins. */
      cache?: NonNullable<SharedImageLoader["cache"]>;
    };

/**
 * Output format. Format-specific options live on the variant that supports them, so `quality`
 * cannot be paired with PNG/ICO/raw, and `lossless` is WebP-only. For WebP,
 * `lossless` takes precedence over `quality`. Omitting both encodes losslessly.
 *
 * @internal
 */
export type SharedOutputFormat =
  | { format?: "png" }
  | { format: "jpeg"; quality?: number }
  | { format: "webp"; quality?: number; lossless?: boolean }
  | { format: "ico" }
  | { format: "raw" };

/**
 * Animation output format. `quality` and `lossless` are WebP-only. `lossless` takes
 * precedence over `quality`. Omitting both encodes losslessly.
 *
 * @internal
 */
export type SharedAnimationOutputFormat =
  | { format?: "webp"; quality?: number; lossless?: boolean }
  | { format: "apng" }
  | { format: "gif" };

/**
 * The wrapper-managed extras every render entry point accepts on top of the binding options.
 *
 * @internal
 * @deprecated Will be removed in v3.
 */
export type RenderExtras = {
  fonts?: SharedFontLoader[] | Promise<SharedFontLoader[]>;
  signal?: AbortSignal;
  images?: SharedImagesInput;
};

/**
 * Public `render`/`measure` options for a backend whose binding options are {@link TInternal}.
 *
 * @internal
 * @deprecated Will be removed in v3.
 */
export type BackendRenderOptions<TInternal> = Omit<
  TInternal,
  "images" | "format" | "quality" | "lossless"
> &
  SharedOutputFormat &
  RenderExtras;

/**
 * Public `renderAnimation` options for a backend whose binding options are {@link TInternal}.
 *
 * @internal
 * @deprecated Will be removed in v3.
 */
export type BackendAnimationOptions<TInternal> = Omit<
  TInternal,
  "images" | "format" | "quality" | "lossless"
> &
  SharedAnimationOutputFormat &
  RenderExtras;

/**
 * Public `renderSvg` options for a backend whose binding options are {@link TInternal}.
 *
 * @internal
 * @deprecated Will be removed in v3.
 */
export type BackendSvgOptions<TInternal> = Omit<TInternal, "images"> & RenderExtras;

/** @internal */
export function isBuffer(data: unknown): data is ByteBuf {
  return (
    data instanceof Uint8Array ||
    data instanceof ArrayBuffer ||
    (typeof Buffer !== "undefined" && Buffer.isBuffer(data))
  );
}

/**
 * The native binding copies bare ArrayBuffers but passes typed-array views zero-copy.
 *
 * @internal
 */
export function asView(data: ByteBuf): Uint8Array {
  return data instanceof ArrayBuffer ? new Uint8Array(data) : data;
}

/** @internal */
export function extractFontBuffer(
  font: Exclude<SharedFontLoader, string>,
): FontDetails["data"] | Promise<FontDetails["data"]> {
  if (isBuffer(font)) {
    return font;
  }

  if (typeof font.data !== "function") {
    return font.data;
  }

  return font.data();
}

/**
 * `font` with a URL string turned into a loader that downloads it with `fetch`.
 *
 * @internal
 */
export const toLoader = (
  font: SharedFontLoader,
  fetch?: FetchOptions,
): Exclude<SharedFontLoader, string> =>
  typeof font === "string" ? fontFromUrl(font, fetch) : font;

/** @internal */
export function createFontKey(font: Exclude<SharedFontLoader, string>): string | ByteBuf {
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

/**
 * The face descriptors `font` registers under, which a key must include to keep each face.
 *
 * @internal
 */
export function faceKey(font: Exclude<SharedFontLoader, string | ByteBuf>): string {
  const ranges = unicodeRangeOf(font)
    .map(([start, end]) => `${start}-${end}`)
    .join(",");

  return [
    font.subsetOf ?? font.name ?? "",
    font.weight ?? "",
    font.style ?? "",
    ranges,
    font.generic ?? "",
  ].join(":");
}

/**
 * Normalize an {@link SharedImagesInput} into concrete, deduped {@link ImageSource} entries.
 *
 * @internal
 */
export async function resolveSharedImages(images: SharedImagesInput): Promise<ImageSource[]> {
  const { sources = [], cache } = Array.isArray(images) ? { sources: images } : images;
  const bySrc = new Map(sources.map((image) => [image.src, image]));

  return Promise.all(
    [...bySrc.values()].map(async ({ src, data, cache: own }) => ({
      src,
      data: asView(typeof data === "function" ? await data() : data),
      cache: own ?? cache,
    })),
  );
}

// The bindings re-export the `Shared` names under their public ones, so a mark there would reach the
// users of `@takumi-rs/core`. Only the names of this entry carry it.

/**
 * {@link SharedJsonSource} under its 2.x name.
 *
 * @internal
 * @deprecated Will be removed in v3.
 */
export type JsonSource = SharedJsonSource;

/**
 * {@link SharedFamily} under its 2.x name.
 *
 * @internal
 * @deprecated Will be removed in v3.
 */
export type RegisteredFamilyLike = SharedFamily;

/**
 * {@link SharedFontLoader} under its 2.x name.
 *
 * @internal
 * @deprecated Will be removed in v3.
 */
export type FontLoader = SharedFontLoader;

/**
 * {@link SharedImageLoader} under its 2.x name.
 *
 * @internal
 * @deprecated Will be removed in v3.
 */
export type ImageLoader = SharedImageLoader;

/**
 * {@link SharedImagesInput} under its 2.x name.
 *
 * @internal
 * @deprecated Will be removed in v3.
 */
export type ImagesInput = SharedImagesInput;

/**
 * {@link SharedOutputFormat} under its 2.x name.
 *
 * @internal
 * @deprecated Will be removed in v3.
 */
export type OutputFormatOptions = SharedOutputFormat;

/**
 * {@link SharedAnimationOutputFormat} under its 2.x name.
 *
 * @internal
 * @deprecated Will be removed in v3.
 */
export type AnimationOutputFormatOptions = SharedAnimationOutputFormat;

/**
 * {@link resolveSharedImages} under its 2.x name.
 *
 * @internal
 * @deprecated Will be removed in v3.
 */
export const resolveImageLoaders: typeof resolveSharedImages = resolveSharedImages;

/** How many times a render registers its fonts before it renders with whichever the backend still holds. */
const REGISTER_ATTEMPTS = 3;

/**
 * What a {@link FontRegistry} needs from a backend: its registration, and the cache behind it.
 *
 * @internal
 * @deprecated Will be removed in v3.
 */
export type FontBackend<TFamily extends SharedFamily> = {
  /** Registers a font under `key`; it is never released for space. */
  registerFont(font: Font, key: string): Awaitable<TFamily[]>;
  /** Registers a font a render's `fonts` list loaded under `key`, released for space past the budget. */
  cacheFont(font: Font, key: string): Awaitable<TFamily[]>;
  /** The families a registration under `key` added while the backend holds them; `pin` keeps them. */
  cachedFonts(key: string, pin: boolean): TFamily[] | null | undefined;
};

/**
 * Font registration shared by every backend: asks the backend whether it still holds a font before
 * loading it, loads a font once however many renders ask for it at the same time, and turns a set
 * of {@link SharedFontLoader}s plus an {@link SharedImagesInput} into the `fontFamilies`/`images` the binding
 * expects. The backend keeps the fonts and releases them; this keeps no record of its own.
 *
 * @internal
 * @deprecated Will be removed in v3.
 */
export class FontRegistry<TFamily extends SharedFamily> {
  private readonly loading = new Map<string, Promise<TFamily[]>>();
  /** A key for each buffer passed as a font, since the backend only takes string keys. */
  private readonly bufferKeys = new WeakMap<ByteBuf, string>();
  private buffers = 0;

  constructor(private readonly backend: FontBackend<TFamily>) {}

  /**
   * Registers one font unless the backend still holds it. A `pinned` font, as `registerFont`
   * registers, is never released for space.
   */
  async register(font: SharedFontLoader, pinned = true): Promise<TFamily[]> {
    const loader = toLoader(font);
    const key = this.keyOf(loader);
    const held = this.backend.cachedFonts(key, pinned);

    if (held) {
      return held;
    }

    const pending = this.loading.get(key);

    if (pending) {
      return pinned
        ? pending.then(() => this.backend.cachedFonts(key, true) ?? this.register(loader))
        : pending;
    }

    const load = Promise.resolve(extractFontBuffer(loader))
      .then((data) => {
        const view = asView(data);
        const input = isBuffer(loader)
          ? view
          : { ...loader, unicodeRange: unicodeRangeOf(loader), data: view };

        return pinned ? this.backend.registerFont(input, key) : this.backend.cacheFont(input, key);
      })
      .finally(() => this.loading.delete(key));

    this.loading.set(key, load);

    return load;
  }

  private keyOf(loader: Exclude<SharedFontLoader, string>) {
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

    const assigned = `buffer:${++this.buffers}`;

    this.bufferKeys.set(buffer, assigned);

    return assigned;
  }

  /**
   * Registers `fonts` and resolves lazy `images`, then calls `use` with the `images` and
   * `fontFamilies` the binding expects while the backend holds every font. Explicit `fontFamilies`
   * wins over the registered set.
   */
  async resolveResources<T>(
    fonts: SharedFontLoader[] | undefined,
    images: SharedImagesInput | undefined,
    fontFamilies: string[] | undefined,
    use: (resources: { images?: ImageSource[]; fontFamilies?: string[] }) => Awaitable<T>,
  ): Promise<T> {
    const resolvedImages = images ? await resolveSharedImages(images) : undefined;
    const loaders = fonts?.map((font) => toLoader(font)) ?? [];

    for (let attempt = 1; ; attempt++) {
      const families = await Promise.all(loaders.map((loader) => this.register(loader, false)));

      // Nothing yields from this check into `use`, and backends only release fonts on this
      // thread, so no other render can release these fonts before the render takes them.
      if (
        attempt === REGISTER_ATTEMPTS ||
        loaders.every((loader) => this.backend.cachedFonts(this.keyOf(loader), false))
      ) {
        const registered = fonts && [...new Set(families.flat().map((family) => family.name))];

        return use({ images: resolvedImages, fontFamilies: fontFamilies ?? registered });
      }
    }
  }
}

/**
 * The binding options {@link withRenderInput} passes on: extras stripped, resolved resources merged in.
 *
 * @internal
 * @deprecated Will be removed in v3.
 */
export type ResolvedRenderOptions<TOptions> = Omit<
  TOptions,
  keyof RenderExtras | "fontFamilies"
> & {
  images?: ImageSource[];
  fontFamilies?: string[];
};

/**
 * Shared body for every backend render entry point: subsets and registers `fonts` against `source`,
 * resolves `images`/`fontFamilies`, and enforces one abort policy: `signal` is checked before and
 * after the (network-bound) resource resolution. Then calls `call` with the binding options and the
 * `signal` for the backend to forward into a native call when it supports cancellation.
 *
 * @internal
 * @deprecated Will be removed in v3.
 */
export async function withRenderInput<
  TOptions extends RenderExtras & { fontFamilies?: string[] },
  TFamily extends SharedFamily,
  TResult,
>(
  registry: FontRegistry<TFamily>,
  options: TOptions,
  source: CodepointSource,
  call: (
    options: ResolvedRenderOptions<TOptions>,
    signal: AbortSignal | undefined,
  ) => Awaitable<TResult>,
): Promise<TResult> {
  const { fonts, fontFamilies, signal, images, ...rest } = options;
  signal?.throwIfAborted();

  const resolvedFonts = await fonts;

  return registry.resolveResources(
    resolvedFonts &&
      subsetFonts({
        fonts: resolvedFonts,
        source: [...(Array.isArray(source) ? source : [source]), LIST_MARKER_CHARACTERS],
      }),
    images,
    fontFamilies,
    (resolved) => {
      signal?.throwIfAborted();

      return call({ ...rest, ...resolved }, signal);
    },
  );
}
export { warn } from "./warning";
