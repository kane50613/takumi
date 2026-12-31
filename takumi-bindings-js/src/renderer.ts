import type { FetchOptions, ImageFetchCache } from "@takumi-rs/helpers";
import {
  asView,
  createFontKey,
  defaultStore,
  type DownloadTotal,
  extractFontBuffer,
  faceKey,
  fetchImagesSettled,
  isBuffer,
  mayUse,
  shownUrl,
  sourceUrlOf,
  type SharedFamily as RegisteredFamilyLike,
  type SharedFontLoader as FontLoader,
  toLoader,
  unicodeRangeOf,
} from "@takumi-rs/helpers/renderer";
import type { ByteBuf, Font } from "./image";
export type { ByteBuf, Font, FontDetails, ImageSource } from "./image";
export type {
  SharedAnimationOutputFormat as AnimationOutputFormatOptions,
  SharedFamily as RegisteredFamilyLike,
  SharedFontLoader as FontLoader,
  SharedImageLoader as ImageLoader,
  SharedImagesInput as ImagesInput,
  SharedOutputFormat as OutputFormatOptions,
} from "@takumi-rs/helpers/renderer";
export { resolveSharedImages as resolveImageLoaders } from "@takumi-rs/helpers/renderer";
import type { ListedFont } from "./prepared";
import { type WarningOptions, warnFontLoadFailed } from "./warning";
import { rethrowWasmTrap } from "./wasm-instance";

/**
 * What a wasm binding returns at once and a native one later.
 *
 * @internal
 */
export type Awaitable<T> = T | Promise<T>;

/**
 * The fonts one render sees, as a document's one `FontFaceSet` holds its faces and marks the ones
 * that failed.
 *
 * @internal
 */
export type FontScope = {
  /** The lease holding the font lookups for this read. */
  loading?: number;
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
export function fontScope(
  listed: string[] | undefined,
  failed: string[],
  loading?: number,
): FontScope {
  return {
    ...(loading === undefined ? {} : { loading }),
    ...(listed ? { listed } : {}),
    ...(failed.length > 0 ? { failed } : {}),
  };
}

/**
 * What a {@link FontRegistry} needs from a backend: its registration, and the cache behind it. The
 * cache evicts one font file at a time, and a render leases the files it uses until it settles.
 *
 * @internal
 */
export type FontBackend<TFamily extends RegisteredFamilyLike> = {
  /** The key of a font's bytes in this process, which keys a font passed as bytes. */
  hashFont(data: Uint8Array): string;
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
  nextFontFiles(lease: number, failed: string[]): string[];
  /** Opens a set of leases, which keeps the files a render uses from eviction until `releaseFonts`. */
  leaseFonts(): number;
  /** Releases the leases `leaseFonts` opened, so the backend can evict their files. */
  releaseFonts(lease: number): void;
  /** Forgets the fonts registered under `keys` that no render leases, returning those keys and the ones nothing is under. */
  dropFonts(keys: string[]): string[];
};

/** How {@link FontRegistry.resolveResources} loads and hands over fonts. */
type ResolveOptions = WarningOptions & {
  fonts?: FontLoader[];
  /** Which URLs the render may use fonts from. */
  allowUrl?: FetchOptions["allowUrl"];
  /** The font stack, which wins over the families of `fonts`. */
  fontFamilies?: string[];
  /** The fonts join the renderer's registered fallback chain instead of naming the render's families. */
  implicitFamilies?: boolean;
  /** Leases the `@font-face` files a prepared render loaded, and returns the ones that failed to load again. */
  holdFiles?: (lease: number) => Promise<string[]>;
};

/**
 * The fonts a render uses, as {@link fontScope} takes them.
 *
 * @internal
 */
export type ResolvedResources = {
  fontFamilies?: string[];
  /** The keys of `fonts`, in order. */
  listed: string[];
  /** The held `@font-face` files that failed to load again and the optional fonts that failed. */
  failed: string[];
};

/**
 * How a render fetches `@font-face` files and the fonts its `fonts` list names by URL.
 *
 * @internal
 */
export type FontFetch = FetchOptions & { fetchCache?: ImageFetchCache; total?: DownloadTotal };

/**
 * How a render loads fonts: leased to `lease`, adding the key or URL of each optional font and
 * `@font-face` file that fails to `failed`.
 *
 * @internal
 */
export type FontLoad = WarningOptions & {
  lease: number;
  failed: string[];
  allowUrl?: FetchOptions["allowUrl"];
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
 * Where the downloaded fonts a backend keeps came from. A backend can hold a font before the call
 * that hands it over settles, so its source counts from before that call.
 */
class FontSources {
  private readonly kept = new Map<string, string>();
  /** The sources being handed over, beside the kept one a backend may still hold. */
  private readonly pending = new Map<string, string[]>();

  /** Hands the font under `key` to a backend with `hand`, its bytes downloaded from `url`. */
  async handOver<T>(key: string, url: string | undefined, hand: () => Awaitable<T>): Promise<T> {
    if (url !== undefined) {
      this.pending.set(key, [...(this.pending.get(key) ?? []), url]);
    }

    try {
      const result = await hand();

      if (url === undefined) {
        this.kept.delete(key);
      } else {
        this.kept.set(key, url);
      }

      return result;
    } finally {
      this.settle(key, url);
    }
  }

  private settle(key: string, url: string | undefined): void {
    const urls = this.pending.get(key);

    if (url === undefined || !urls) {
      return;
    }

    urls.splice(urls.indexOf(url), 1);

    if (urls.length === 0) {
      this.pending.delete(key);
    }
  }

  has(key: string): boolean {
    return this.kept.has(key) || this.pending.has(key);
  }

  mayUse(key: string, allowUrl: FetchOptions["allowUrl"]): boolean {
    return (
      mayUse(this.kept.get(key), allowUrl) &&
      (this.pending.get(key) ?? []).every((url) => mayUse(url, allowUrl))
    );
  }

  /** The keys `allowUrl` refuses. */
  refused(allowUrl: FetchOptions["allowUrl"]): string[] {
    return [...new Set([...this.kept.keys(), ...this.pending.keys()])].filter(
      (key) => !this.mayUse(key, allowUrl),
    );
  }

  /** Forgets the kept source of `key`, whose font the backend no longer holds for it alone. */
  forget(key: string): void {
    this.kept.delete(key);
  }
}

/**
 * Font registration shared by every backend: asks the backend whether it still holds a font before
 * loading it, loads a font once however many renders ask for it at the same time, and turns a set
 * of {@link FontLoader}s into the `fontFamilies` the binding expects. The backend keeps the fonts and
 * evicts them; this records only where the downloaded ones came from, and hands out none that a
 * render's `allowUrl` refuses.
 * @internal
 */
export class FontRegistry<TFamily extends RegisteredFamilyLike> {
  private readonly loading = new Map<string, Promise<TFamily[]>>();
  /** A key for each buffer passed as a font, by its bytes, since the backend only takes string keys. */
  private readonly bufferKeys = new WeakMap<ByteBuf, string>();
  /** The keys of fonts loaded with `cache: "none"` that no render has asked to keep since. */
  private readonly transient = new Set<string>();
  /** The keys of `transient` whose renders settled, forgotten once no render leases their files. */
  private readonly unkept = new Set<string>();
  /** The leases `leased` holds open. */
  private readonly open = new Set<number>();
  /** The URL each downloaded font the backend keeps came from, by its key. */
  private readonly fontSources = new FontSources();
  /** The same for `@font-face` files, by the URL their rule names. */
  private readonly fileSources = new FontSources();

  constructor(private readonly backend: FontBackend<TFamily>) {}

  /**
   * Registers one font unless the backend still holds it, its file leased to the render that
   * `lease` names. Without a lease, as `registerFont` registers, it is never evicted.
   */
  async register(
    font: FontLoader,
    lease?: number,
    allowUrl?: FetchOptions["allowUrl"],
  ): Promise<TFamily[]> {
    const loader = toLoader(font);
    const key = this.keyOf(loader);
    const pinned = lease === undefined;
    const keeps = pinned || isBuffer(loader) || loader.cache !== "none";
    const held = this.held(key, pinned, lease, allowUrl);

    if (held) {
      // `registerFont` puts the font in every render's reach.
      if (pinned) {
        this.fontSources.forget(key);
      }

      if (keeps) {
        this.keep(key);
      }

      return held;
    }

    const pending = this.loading.get(key);

    if (pending) {
      // The render loading it leases its file until that render settles, after this continues.
      return pending.then(() => this.register(loader, lease, allowUrl));
    }

    let bytes: ByteBuf | undefined;
    const load = Promise.resolve()
      .then(() => extractFontBuffer(loader))
      .then((data) => {
        const view = asView(data);
        bytes = data;
        const input = isBuffer(loader) ? view : { ...loader, data: view };

        return this.fontSources.handOver(key, pinned ? undefined : sourceUrlOf(data), () =>
          lease === undefined
            ? this.backend.registerFont(input, key)
            : this.backend.cacheFont(input, key, lease),
        );
      })
      .catch((error: unknown) => {
        rethrowWasmTrap(error);
        if (
          error instanceof Error &&
          !describedFontError(error) &&
          (bytes !== undefined || error.message === "Unsupported font format")
        ) {
          throw new FontLoadError(error, fontSource(loader, bytes));
        }
        throw error;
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

  /**
   * The families of the font the backend holds under `key`, none when it holds none or `allowUrl`
   * refuses where it came from. A render gets kept fonts only from here and {@link leaseFontFiles}.
   */
  private held(
    key: string,
    pin: boolean,
    lease: number | undefined,
    allowUrl: FetchOptions["allowUrl"],
  ): TFamily[] | undefined {
    const families = this.backend.cachedFonts(key, pin, lease);

    return families && this.fontSources.mayUse(key, allowUrl) ? families : undefined;
  }

  /** Loads each of `fonts` the backend does not hold under `load`, and returns whether any was loaded. */
  async cache(fonts: FontLoader[], load: FontLoad): Promise<boolean> {
    const loaders = fonts
      .map((font) => toLoader(font))
      .filter((loader) => !this.held(this.keyOf(loader), false, load.lease, load.allowUrl));

    await Promise.all(loaders.map((loader) => this.admit(loader, load)));

    return loaders.length > 0;
  }

  /** {@link register} for a render's `fonts` list, adding an optional font that fails to `load` instead of rejecting. */
  private async admit(loader: Exclude<FontLoader, string>, load: FontLoad): Promise<TFamily[]> {
    try {
      return await this.register(loader, load.lease, load.allowUrl);
    } catch (error) {
      if (isBuffer(loader) || !loader.optional) {
        throw error;
      }

      load.failed.push(this.keyOf(loader));
      warnFontLoadFailed(
        describedFontError(error) ? undefined : fontSource(loader),
        error,
        load.onWarning,
      );

      return [];
    }
  }

  /** A prepared document may outlive the renderer that held its fonts. */
  dispose(): void {
    this.transient.clear();
    this.unkept.clear();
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
    if (this.transient.size === 0) {
      return;
    }

    for (const font of fonts ?? []) {
      const key = this.keyOf(font);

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
      this.fontSources.forget(key);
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
    return failed.length > 0 ? fonts.filter((font) => !failed.includes(this.keyOf(font))) : fonts;
  }

  /** Removes from `failed` the keys of `fonts`, which load again. */
  clearFailures(fonts: FontLoader[], failed: string[]): void {
    const keys = new Set(fonts.map((font) => this.keyOf(font)));

    failed.splice(0, failed.length, ...failed.filter((source) => !keys.has(source)));
  }

  /** The key the backend keeps `font` under. */
  keyOf(font: FontLoader): string {
    const loader = toLoader(font);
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

    const view = asView(buffer);
    const assigned = `buffer:${view.length}:${this.backend.hashFont(view)}`;

    this.bufferKeys.set(buffer, assigned);

    return assigned;
  }

  /**
   * The kept `@font-face` files `allowUrl` refuses. A binding draws with every file it holds, so a
   * render marks these as failed.
   */
  refusedFiles(allowUrl: FetchOptions["allowUrl"]): string[] {
    return this.fileSources.refused(allowUrl);
  }

  /** Leases each of the `@font-face` files `urls` the render may use to it, returning the others. */
  leaseFontFiles(urls: string[], load: Pick<FontLoad, "lease" | "allowUrl">): string[] {
    return urls.filter(
      (url) =>
        !this.backend.cachedFontFile(url, load.lease) ||
        !this.fileSources.mayUse(url, load.allowUrl),
    );
  }

  nextFontFiles(lease: number, failed: string[]): string[] {
    return this.backend.nextFontFiles(lease, failed);
  }

  /** Fetches the `@font-face` files `urls` with `fetch` and loads each under `load`, adding the ones that fail to it, which it also returns. */
  async loadFontFiles(urls: string[], fetch: FontFetch, load: FontLoad): Promise<string[]> {
    const { images, failed } = await fetchImagesSettled({
      ...fetch,
      urls,
      store: downloadStore(fetch.fetch),
    });
    const fetched = new Map(images.map(({ src, data }) => [src, data]));
    const errors = new Map(failed.map(({ src, error }) => [src, error]));
    const settled = await Promise.all(
      urls.map(async (url): Promise<[string, unknown][]> => {
        const data = fetched.get(url);

        if (data === undefined) {
          return [[url, errors.get(url) ?? new Error(`Fetching ${url} needs your own fetch`)]];
        }

        try {
          await this.fileSources.handOver(url, sourceUrlOf(data), () =>
            this.backend.cacheFontFile(url, asView(data), load.lease),
          );

          return [];
        } catch (error) {
          return [[url, error]];
        }
      }),
    );

    const failures = settled.flat();

    for (const [url, error] of failures) {
      load.failed.push(url);
      warnFontLoadFailed(shownUrl(url), error, load.onWarning);
    }

    return failures.map(([url]) => url);
  }

  /**
   * Registers `fonts`, then calls `use` with what the binding expects. Every font stays leased until
   * what `use` returns settles.
   */
  async resolveResources<T>(
    { fonts, fontFamilies, implicitFamilies, holdFiles, onWarning, allowUrl }: ResolveOptions,
    use: (resources: ResolvedResources) => Awaitable<T>,
  ): Promise<T> {
    return this.leased(async (lease) => {
      const load: FontLoad = { lease, failed: [], onWarning, allowUrl };
      const loaders = fonts?.map((font) => toLoader(font)) ?? [];
      const families = await Promise.all(loaders.map((loader) => this.admit(loader, load)));
      const failed = [...load.failed, ...((await holdFiles?.(lease)) ?? [])];
      const registered =
        fonts && !implicitFamilies
          ? [...new Set(families.flat().map((family) => family.name))]
          : undefined;

      return use({
        fontFamilies: fontFamilies ?? registered,
        // A failed font the backend holds for another render stays out of this one.
        listed: loaders
          .map((loader) => this.keyOf(loader))
          .filter((key) => !load.failed.includes(key) || !this.fontSources.has(key)),
        failed,
      });
    });
  }
}

function isDataUrl(url: string): boolean {
  try {
    return new URL(url).protocol === "data:";
  } catch {
    return false;
  }
}

function fontSource(loader: Exclude<FontLoader, string>, data?: ByteBuf): string | undefined {
  const name = isBuffer(loader) ? undefined : loader.name;
  const url = (isBuffer(loader) ? undefined : sourceUrlOf(loader.data)) ?? sourceUrlOf(data);
  const size = data === undefined ? undefined : `${data.byteLength} bytes`;
  const label = (
    url === undefined
      ? [name, size]
      : isDataUrl(url)
        ? [name, "data URL", size]
        : [name, shownUrl(url)]
  )
    .filter(Boolean)
    .join(", ");
  if (label) {
    return label;
  }

  const key = createFontKey(loader);
  return typeof key === "string" ? shownUrl(key) : undefined;
}

class FontLoadError extends Error {
  constructor(error: Error, source: string | undefined) {
    super(source ? `${error.message} (${source})` : error.message, { cause: error });
    this.name = error.name;
  }
}

function describedFontError(error: unknown): boolean {
  return (
    error instanceof FontLoadError ||
    (error instanceof Error && error.message.startsWith("Unsupported font format ("))
  );
}
