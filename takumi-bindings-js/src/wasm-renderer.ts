import { type Cache, createCache, type SharedCacheOptions } from "./cache";
import { type JobEngine, type JobFont, jobFontBackend } from "./job";
import {
  type FontBackend,
  type FontLoader,
  FontRegistry,
  type RegisteredFamilyLike,
} from "./renderer";
import type { CacheKind, CacheOptions, CacheStats, CssInput } from "./types";

/**
 * A renderer binding whose fonts a {@link FontRegistry} loads: a wasm one, which registers a font
 * through a job, or a native one, which registers it at once.
 *
 * @internal
 */
export type WasmBinding<TFamily extends RegisteredFamilyLike> = Pick<
  FontBackend<TFamily>,
  "cachedFonts"
> &
  (
    | Pick<FontBackend<TFamily>, "registerFont">
    | {
        /** Starts a job that registers `font` once its first step hands it the bytes as font 0. */
        beginFont(font: JobFont): unknown;
      }
  ) & {
    cacheStats(): CacheStats;
    clearCache(kind?: CacheKind): void;
    free(): void;
  };

/** How `binding` registers fonts. */
function fontBackendOf<TFamily extends RegisteredFamilyLike>(
  binding: WasmBinding<TFamily> & JobEngine<never>,
): FontBackend<TFamily> {
  if ("beginFont" in binding) {
    return jobFontBackend(binding);
  }

  return binding;
}

/**
 * A WebAssembly binary, or something that resolves to one: its module namespace, a promise of
 * either, or a function returning one.
 *
 * @internal
 */
export type WasmSource<TInit> =
  | TInit
  | { default: TInit }
  | Promise<TInit | { default: TInit }>
  | (() => Promise<TInit | { default: TInit }>);

async function unwrapSource<TInit>(source: WasmSource<TInit>): Promise<TInit> {
  const resolved = source instanceof Function ? await source() : await source;

  return typeof resolved === "object" && resolved !== null && "default" in resolved
    ? resolved.default
    : resolved;
}

/**
 * A wasm-bindgen module that loads once, from `init`, `initSync`, or a bundler entry that calls
 * `init` without awaiting it. A failed load lets the next `init` try again.
 *
 * @internal
 */
export class WasmModule<TInit, TSync, TOutput> {
  private loading: Promise<TOutput> | undefined;
  private failed = false;
  private output: TOutput | undefined;

  constructor(
    private readonly initAsync: (
      source?: { module_or_path: TInit | Promise<TInit> } | TInit | Promise<TInit>,
    ) => Promise<TOutput>,
    private readonly initSyncFn: (source: { module: TSync } | TSync) => TOutput,
  ) {}

  /** Starts loading the module from `source`, unless a load is under way or done. */
  init(
    source?: { module_or_path: TInit | Promise<TInit> } | TInit | Promise<TInit>,
  ): Promise<TOutput> {
    if (this.output !== undefined) {
      return Promise.resolve(this.output);
    }

    if (!this.loading || this.failed) {
      const loading = this.initAsync(source).then((output) => (this.output = output));

      this.failed = false;
      // A bundler entry starts loading without awaiting it, so a failure waits for the first render.
      loading.catch(() => {
        this.failed = true;
      });
      this.loading = loading;
    }

    return this.loading;
  }

  /** Loads the module from its bytes or a compiled `WebAssembly.Module`. */
  initSync(source: { module: TSync } | TSync): TOutput {
    if (this.output !== undefined) {
      return this.output;
    }

    // wasm-bindgen would replace the instance a pending load finishes with, under any renderer
    // made in between.
    if (this.loading && !this.failed) {
      throw new Error("The wasm module is already loading. Await init() instead of initSync()");
    }

    this.output = this.initSyncFn(source);
    this.failed = false;
    this.loading = Promise.resolve(this.output);

    return this.output;
  }

  /** Whether the module has loaded. */
  isLoaded(): boolean {
    return this.output !== undefined;
  }

  /**
   * Settles once the module has loaded. A load not yet started begins from `source`, and rejects
   * when there is none. Once a load is under way or done, `source` is never read.
   */
  whenLoaded(source?: WasmSource<TInit>): Promise<unknown> {
    if (source !== undefined && this.output === undefined && (!this.loading || this.failed)) {
      return this.init({ module_or_path: unwrapSource(source) });
    }

    return (
      this.loading ??
      Promise.reject(
        new Error("The WebAssembly module has not loaded. Pass its binary as `module`"),
      )
    );
  }
}

/**
 * The fonts, cache, and memory of a wasm document renderer, such as a PDF renderer or a painter.
 *
 * @internal
 */
export class WasmRenderer<
  TFamily extends RegisteredFamilyLike,
  TInner extends WasmBinding<TFamily> & JobEngine<never>,
> {
  /** The renderer's cache, which starts empty again when `configure` sets it. */
  readonly cache: Cache;
  private bound: { inner: TInner; fonts: FontRegistry<TFamily> } | undefined;
  private registering: Promise<unknown> | undefined;
  private cacheOptions: CacheOptions | undefined;
  private freed = false;

  constructor(
    private readonly module: Pick<WasmModule<unknown, unknown, unknown>, "isLoaded" | "whenLoaded">,
    private readonly create: (cache: CacheOptions | undefined) => TInner,
    private readonly initialFonts: FontLoader[] = [],
    cache?: SharedCacheOptions,
  ) {
    this.cache = createCache({
      configure: (options) => {
        this.cacheOptions = options;
        // The renderer it replaces frees its memory once collected, since a render may still use it.
        this.bound = undefined;
        this.registering = undefined;
      },
      clear: (kind) => this.bound?.inner.clearCache(kind),
      stats: () => this.bound?.inner.cacheStats(),
    });

    if (cache) {
      this.cache.configure(cache);
    }
  }

  /** The renderer and its fonts, made once the module has loaded from `source` or an earlier load. */
  protected async ready(
    source?: WasmSource<unknown>,
  ): Promise<{ inner: TInner; fonts: FontRegistry<TFamily> }> {
    this.live();
    await this.module.whenLoaded(source);

    const bound = this.bind();

    // A registration that failed starts again on the next render.
    this.registering ??= Promise.all(this.initialFonts.map((font) => bound.fonts.register(font)));
    await this.registering.catch((error: unknown) => {
      this.registering = undefined;

      throw error;
    });

    return bound;
  }

  /** The renderer if it has been made, throwing once it has been freed. */
  private live(): { inner: TInner; fonts: FontRegistry<TFamily> } | undefined {
    if (this.freed) {
      throw new Error("Renderer has been freed");
    }

    return this.bound;
  }

  private bind(): { inner: TInner; fonts: FontRegistry<TFamily> } {
    const bound = this.live();

    if (bound) {
      return bound;
    }

    const inner = this.create(this.cacheOptions);

    this.bound = { inner, fonts: new FontRegistry(fontBackendOf<TFamily>(inner)) };

    return this.bound;
  }

  /** Releases the underlying wasm memory. */
  free(): void {
    this.freed = true;
    this.bound?.inner.free();
    this.bound = undefined;
  }

  /** Releases the underlying wasm memory at the end of a `using` block. */
  [Symbol.dispose](): void {
    this.free();
  }
}

/**
 * The `css` option followed by the sheets a document brings, or `undefined` for none.
 *
 * @internal
 */
export function sheetsOf(
  css: CssInput | readonly CssInput[] | undefined,
  documentCss: string[],
): CssInput[] | undefined {
  const own: readonly CssInput[] = css === undefined ? [] : isCssList(css) ? css : [css];
  const sheets = [...own, ...documentCss];

  return sheets.length > 0 ? sheets : undefined;
}

/** Narrows the `css` option, which takes one entry or a list of them. */
function isCssList(css: CssInput | readonly CssInput[]): css is readonly CssInput[] {
  return Array.isArray(css);
}

/**
 * A function returning the one value `create` makes on the first call.
 *
 * @internal
 */
export function lazy<T>(create: () => T): () => T {
  let value: T | undefined;

  return () => (value ??= create());
}
