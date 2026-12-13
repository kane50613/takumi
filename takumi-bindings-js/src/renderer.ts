import { codedError } from "./error";
import type { FetchOptions } from "./fetch";
import { fetchImages } from "./fetch/images";
import { defaultStore } from "./fetch/store";
import { fontFromUrl, type GenericFontFamily } from "./fonts";
import type { CacheMode, RgbaImage, TakumiWarning } from "./types";
import type { JsonSource } from "./node-source";
import type { JobExtras, JobFont } from "./job";
import type { ListedFont } from "./prepared";
import { fontLoadFailed } from "./warning";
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
export type WrapperOptions = "images" | "fontScope";

/**
 * The fonts one render sees, as a document's one `FontFaceSet` holds its faces and marks the ones
 * that failed.
 *
 * @internal
 */
export type FontScope = {
  /** The keys of the render's `fonts` list, in order, which scope it to the fonts it lists. */
  listed?: string[];
  /** The `@font-face` files and optional fonts that failed to load, which the render moves on from. */
  failed?: string[];
};

/**
 * The scope of a render that lists the fonts under `listed` and saw `failed` fail. It leaves out
 * what is empty, as a binding reads a present `undefined` as a value.
 *
 * @internal
 */
export function fontScope(listed: string[] | undefined, failed: string[]): FontScope {
  return { ...(listed ? { listed } : {}), ...(failed.length > 0 ? { failed } : {}) };
}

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
 * Public `prepareAnimation` options for a backend whose binding options are {@link TInternal}.
 *
 * @internal
 */
export type BackendPrepareAnimationOptions<TInternal extends { scenes: { node: unknown }[] }> =
  AnimationLayout<TInternal> & PrepareExtras;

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
 * What a {@link FontRegistry} needs from a backend: its registration, and the cache behind it. The
 * cache evicts one font file at a time, and a render leases the files it uses until it settles.
 *
 * @internal
 */
export type FontBackend<TFamily extends RegisteredFamilyLike> = {
  /** Registers a font under `key`; it is never evicted. */
  registerFont(font: Font, key: string): Awaitable<TFamily[]>;
  /** Registers a font a render's `fonts` list loaded under `key`, its file leased to `lease`. */
  cacheFont(font: Font, key: string, lease: number): Awaitable<TFamily[]>;
  /**
   * The families a registration under `key` added while the backend holds its file. `pin` keeps the
   * file for good, and `lease` leases it.
   */
  cachedFonts(key: string, pin: boolean, lease?: number): TFamily[] | null | undefined;
  /** Loads the `@font-face` file `url` names, leased to `lease`. */
  cacheFontFile(url: string, data: Uint8Array, lease: number): Awaitable<void>;
  /** Whether the backend holds the `@font-face` file `url`, leasing it to `lease` when it does. */
  cachedFontFile(url: string, lease: number): boolean;
  /** Opens a set of leases, which keeps the files a render uses from eviction until `releaseFonts`. */
  leaseFonts(): number;
  /** Releases the leases `leaseFonts` opened, so the backend can evict their files. */
  releaseFonts(lease: number): void;
  /** Forgets the fonts registered under `keys` that no render leases, returning those keys and the ones nothing is under. */
  dropFonts(keys: string[]): string[];
};

/**
 * The `@font-face` files a prepared render loaded, and how to load the ones evicted since.
 *
 * @internal
 */
export type HeldFontFiles = {
  urls: string[];
  /** Loads `urls` under `load`, and the next sources their rules reach when one fails, returning the ones that failed. */
  load(urls: string[], load: FontLoad): Promise<string[]>;
};

/** How {@link FontRegistry.resolveResources} loads and hands over fonts. */
type ResolveOptions = {
  /** The `@font-face` files a prepared render loaded, leased again or loaded again. */
  files?: HeldFontFiles;
  /** The fonts join the renderer's registered fallback chain instead of naming the render's families. */
  implicitFamilies?: boolean;
  /** Where loading the fonts adds its warnings, which a caller still holds when the load rejects. */
  warnings?: TakumiWarning[];
};

/** The resources a render uses, as the binding expects them. */
type ResolvedResources = {
  images?: ImageSource[];
  fontFamilies?: string[];
  /** The render's `fonts` list, with the held `@font-face` files that failed to load again and the optional fonts that failed. */
  fontScope: FontScope;
  /** The warnings loading the fonts gave. */
  warnings: TakumiWarning[];
};

/**
 * How a render loads fonts: leased to `lease`, adding the key or URL of each optional font and
 * `@font-face` file that fails to `failed`, and the warning it gives to `warnings`.
 *
 * @internal
 */
export type FontLoad = { lease: number; failed: string[]; warnings: TakumiWarning[] };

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
 * Font registration shared by every backend: asks the backend whether it still holds a font before
 * loading it, loads a font once however many renders ask for it at the same time, and turns a set
 * of {@link FontLoader}s plus an {@link ImagesInput} into the `fontFamilies`/`images` the binding
 * expects. The backend keeps the fonts and evicts them; this keeps no record of its own.
 * @internal
 */
export class FontRegistry<TFamily extends RegisteredFamilyLike> {
  private readonly loading = new Map<string, Promise<TFamily[]>>();
  /** The bytes of the fonts renders are loading, by key. */
  private readonly fetching = new Map<string, Promise<Uint8Array>>();
  /** A key for each buffer passed as a font, by its bytes, since the backend only takes string keys. */
  private readonly bufferKeys = new WeakMap<ByteBuf, string>();
  /** The keys of fonts loaded with `cache: "none"` that no render has asked to keep since. */
  private readonly transient = new Set<string>();
  /** The keys of `transient` whose renders settled, forgotten once no render leases their files. */
  private readonly unkept = new Set<string>();
  /** The leases `leased` holds open. */
  private readonly open = new Set<number>();

  constructor(private readonly backend: FontBackend<TFamily>) {}

  /**
   * Registers one font unless the backend still holds it, its file leased to the render that
   * `lease` names. Without a lease, as `registerFont` registers, it is never evicted.
   */
  async register(font: FontLoader, lease?: number): Promise<TFamily[]> {
    const loader = toLoader(font);
    const key = this.keyOf(loader);
    const pinned = lease === undefined;
    const keeps = pinned || isBuffer(loader) || loader.cache !== "none";
    const held = this.backend.cachedFonts(key, pinned, lease);

    if (held) {
      if (keeps) {
        this.keep(key);
      }

      return held;
    }

    const pending = this.loading.get(key);

    if (pending) {
      // The render loading it leases its file until that render settles, after this continues.
      return pending.then(() => this.register(loader, lease));
    }

    const load = Promise.resolve(extractFontBuffer(loader))
      .then((data) => {
        const view = asView(data);
        const input = isBuffer(loader) ? view : { ...loader, data: view };

        return lease === undefined
          ? this.backend.registerFont(input, key)
          : this.backend.cacheFont(input, key, lease);
      })
      .catch((error: unknown) => {
        throw codedError(error);
      })
      .then((families) => {
        if (keeps) {
          this.keep(key);
        } else {
          this.transient.add(key);

          // The render that loaded it failed before the load finished, and dropped its fonts already.
          if (lease !== undefined && !this.open.has(lease)) {
            this.unkept.add(key);
            this.dropSettled();
          }
        }

        return families;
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

    const { name, weight, style, generic, cache, optional } = font;
    const unicodeRange = unicodeRangeOf(font);

    return {
      key,
      ...(name === undefined ? {} : { name }),
      ...(weight === undefined ? {} : { weight }),
      ...(style === undefined ? {} : { style }),
      ...(unicodeRange.length > 0 ? { unicodeRange } : {}),
      ...(generic === undefined ? {} : { generic }),
      ...(cache === "none" ? { transient: true } : {}),
      ...(optional ? { optional } : {}),
    };
  }

  /** Whether a render goes on without `font` when it fails. */
  isOptional(font: Exclude<FontLoader, string>): boolean {
    return !isBuffer(font) && font.optional === true;
  }

  /** The bytes of `font`, loaded once however many renders ask for it at the same time. */
  bytes(font: Exclude<FontLoader, string>): Promise<Uint8Array> {
    const key = this.keyOf(font);
    const pending = this.fetching.get(key);

    if (pending) {
      return pending;
    }

    const load = Promise.resolve(extractFontBuffer(font))
      .then(asView)
      .finally(() => this.fetching.delete(key));

    this.fetching.set(key, load);

    return load;
  }

  /** Loads each of `fonts` the backend does not hold under `load`, and returns whether any was loaded. */
  async cache(fonts: FontLoader[], load: FontLoad): Promise<boolean> {
    const loaders = fonts
      .map((font) => toLoader(font))
      .filter((loader) => !this.backend.cachedFonts(this.keyOf(loader), false, load.lease));

    await Promise.all(loaders.map((loader) => this.admit(loader, load)));

    return loaders.length > 0;
  }

  /** {@link register} for a render's `fonts` list, adding an optional font that fails to `load` instead of rejecting. */
  private async admit(loader: Exclude<FontLoader, string>, load: FontLoad): Promise<TFamily[]> {
    try {
      return await this.register(loader, load.lease);
    } catch (error) {
      if (isBuffer(loader) || !loader.optional) {
        throw error;
      }

      const key = this.keyOf(loader);

      load.failed.push(key);
      load.warnings.push(fontLoadFailed(key, error));

      return [];
    }
  }

  /** Calls `use` with a set of leases, released once what it returns settles. */
  async leased<T>(use: (lease: number) => Awaitable<T>): Promise<T> {
    const lease = this.backend.leaseFonts();

    this.open.add(lease);

    try {
      return await use(lease);
    } finally {
      this.open.delete(lease);
      this.backend.releaseFonts(lease);
    }
  }

  /** Calls `use`, and forgets the fonts of `fonts` loaded with `cache: "none"` when it fails. */
  async dropOnFailure<T>(fonts: FontLoader[] | undefined, use: () => Promise<T>): Promise<T> {
    try {
      return await use();
    } catch (error) {
      this.dropUnkept(fonts);
      throw error;
    }
  }

  /**
   * Forgets the fonts of `fonts` loaded with `cache: "none"` that no render asked to keep, once no
   * render leases their files. A render calls it after it settles, which also forgets the ones an
   * earlier render left because another render leased them then.
   */
  dropUnkept(fonts: FontLoader[] | undefined): void {
    for (const font of fonts ?? []) {
      const key = this.key(font);

      if (this.transient.has(key)) {
        this.unkept.add(key);
      }
    }

    this.dropSettled();
  }

  /** Forgets the fonts under `unkept` that no render leases, leaving the others for a later call. */
  private dropSettled() {
    if (this.unkept.size === 0) {
      return;
    }

    for (const key of this.backend.dropFonts([...this.unkept])) {
      this.transient.delete(key);
      this.unkept.delete(key);
    }
  }

  /** Marks the font under `key` as one a render asked to keep. */
  private keep(key: string) {
    this.transient.delete(key);
    this.unkept.delete(key);
  }

  /** `fonts` as loaders, each URL string downloading with `fetch` as the render's other downloads do. */
  loaders(fonts: FontLoader[], fetch: FetchOptions): Exclude<FontLoader, string>[] {
    return fonts.map((font) => toLoader(font, fetch));
  }

  /** `fonts` described for a backend's needs pass. None when no font declares a `unicodeRange`. */
  listed(fonts: FontLoader[]): ListedFont[] | undefined {
    const loaders = fonts.map((font) => toLoader(font));

    if (!loaders.some((loader) => unicodeRangeOf(loader).length > 0)) {
      return undefined;
    }

    return loaders.map((loader) => {
      const key = this.keyOf(loader);

      if (isBuffer(loader) || !("name" in loader)) {
        return { key };
      }

      const { name, weight, style } = loader;

      return { key, name, weight, style, unicodeRange: unicodeRangeOf(loader) };
    });
  }

  /** `fonts` without the ones whose keys `failed` lists. */
  without(fonts: FontLoader[], failed: string[]): FontLoader[] {
    return failed.length > 0 ? fonts.filter((font) => !failed.includes(this.key(font))) : fonts;
  }

  /** The keys the backend keeps `fonts` under. */
  keys(fonts: FontLoader[]): string[] {
    return fonts.map((font) => this.key(font));
  }

  /** Removes from `failed` the keys of `fonts`, which load again. */
  clearFailures(fonts: FontLoader[], failed: string[]): void {
    const keys = new Set(fonts.map((font) => this.key(font)));

    failed.splice(0, failed.length, ...failed.filter((source) => !keys.has(source)));
  }

  /** The key the backend keeps `font` under. */
  private key(font: FontLoader): string {
    return this.keyOf(toLoader(font));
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

  /** Leases each of the `@font-face` files `urls` the backend still holds to `lease`, returning the others. */
  leaseFontFiles(urls: string[], lease: number): string[] {
    return urls.filter((url) => !this.backend.cachedFontFile(url, lease));
  }

  /** Fetches the `@font-face` files `urls` with `fetch` and loads each under `load`, adding the ones that fail to it. */
  async loadFontFiles(urls: string[], fetch: FetchOptions, load: FontLoad): Promise<void> {
    const { images, failed } = await fetchImages({
      ...fetch,
      urls,
      store: downloadStore(fetch.fetch),
    });
    const fetched = new Map(images.map(({ src, data }) => [src, data]));
    const errors = new Map(failed.map(({ src, error }) => [src, error]));
    const failures = await Promise.all(
      urls.map(async (url): Promise<[string, unknown][]> => {
        const data = fetched.get(url);

        if (data === undefined) {
          return [[url, errors.get(url) ?? new Error(`Fetching ${url} needs your own fetch`)]];
        }

        try {
          await this.backend.cacheFontFile(url, asView(data), load.lease);

          return [];
        } catch (error) {
          return [[url, error]];
        }
      }),
    );

    for (const [url, error] of failures.flat()) {
      load.failed.push(url);
      load.warnings.push(fontLoadFailed(url, error));
    }
  }

  /** Leases each held file the backend still holds, and loads the others again, returning the ones that failed. */
  private async holdFiles(files: HeldFontFiles, load: FontLoad): Promise<string[]> {
    const evicted = this.leaseFontFiles(files.urls, load.lease);

    return evicted.length > 0 ? files.load(evicted, load) : [];
  }

  /**
   * Registers `fonts`, resolves lazy `images`, and leases the `@font-face` `files` a prepared render
   * loaded, then calls `use` with the `images` and `fontFamilies` the binding expects. Every font
   * stays leased until what `use` returns settles. Explicit `fontFamilies` wins over the registered
   * set.
   */
  async resolveResources<T>(
    fonts: FontLoader[] | undefined,
    images: ImagesInput | undefined,
    fontFamilies: string[] | undefined,
    use: (resources: ResolvedResources) => Awaitable<T>,
    { files, implicitFamilies = false, warnings = [] }: ResolveOptions = {},
  ): Promise<T> {
    const resolvedImages = images ? await resolveImageLoaders(images) : undefined;
    const loaders = fonts?.map((font) => toLoader(font)) ?? [];

    return this.leased(async (lease) => {
      const load: FontLoad = { lease, failed: [], warnings };
      // Every load settles first, so an optional font that fails after a required one still warns.
      const settled = await Promise.allSettled(loaders.map((loader) => this.admit(loader, load)));
      const rejected = settled.find((result) => result.status === "rejected");

      if (rejected) {
        throw rejected.reason;
      }

      const families = settled.flatMap((result) =>
        result.status === "fulfilled" ? [result.value] : [],
      );
      const failed = [...load.failed, ...(files ? await this.holdFiles(files, load) : [])];
      const registered =
        fonts && !implicitFamilies
          ? [...new Set(families.flat().map((family) => family.name))]
          : undefined;

      return use({
        images: resolvedImages,
        fontFamilies: fontFamilies ?? registered,
        fontScope: fontScope(
          loaders.map((loader) => this.keyOf(loader)),
          failed,
        ),
        warnings: load.warnings,
      });
    });
  }
}
