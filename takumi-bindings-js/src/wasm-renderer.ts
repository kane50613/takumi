import {
  type FontBackend,
  type FontLoader,
  FontRegistry,
  type RegisteredFamilyLike,
} from "./renderer";
import { wasmFailure } from "./wasm-instance";
import type { SourceExtras } from "./prepared";
import type { CacheStats, CssInput, WarningOptions } from "@takumi-rs/helpers";

/**
 * A wasm binding renderer whose fonts a {@link FontRegistry} loads.
 *
 * @internal
 */
export type WasmBinding<TFamily extends RegisteredFamilyLike> = FontBackend<TFamily> & {
  unregisterFont(family: string): boolean;
  clearFonts(): void;
  cacheStats(): CacheStats;
  /** Releases wasm memory. A native renderer goes with the garbage collector. */
  free?(): void;
};

type WasmSource<TInit> = { module_or_path: TInit | Promise<TInit> } | TInit | Promise<TInit>;

/**
 * Loads a wasm-bindgen module, compiling bytes here. The loader wasm-bindgen generates tests its
 * source against `Request` and `Response`, and Node.js loads its HTTP client the first time either
 * is read.
 *
 * @internal
 */
export async function loadWasm<TInit, TOutput>(
  source: WasmSource<TInit> | undefined,
  initAsync: (source?: { module_or_path: TInit }) => Promise<TOutput>,
  initSync: (source: { module: WebAssembly.Module }) => TOutput,
): Promise<TOutput> {
  const held = await source;
  const input =
    typeof held === "object" && held !== null && "module_or_path" in held
      ? await held.module_or_path
      : held;

  if (ArrayBuffer.isView(input) || input instanceof ArrayBuffer) {
    return initSync({ module: await WebAssembly.compile(input) });
  }
  if (input instanceof WebAssembly.Module) {
    return initSync({ module: input });
  }

  return initAsync(input === undefined ? undefined : { module_or_path: input });
}

/** Keeps the rejection of a source that nothing reads from ending the process. */
function ignoreRejection(source: unknown): void {
  if (source instanceof Promise) {
    source.catch(() => {});
  } else if (typeof source === "object" && source !== null && "module_or_path" in source) {
    ignoreRejection(source.module_or_path);
  }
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
    private readonly initAsync: (source?: WasmSource<TInit>) => Promise<TOutput>,
    private readonly initSyncFn: (
      source: { module: TSync | WebAssembly.Module } | TSync,
    ) => TOutput,
    /** What `init` loads when it is given no source. */
    private readonly defaultSource?: () => Promise<TInit> | undefined,
  ) {}

  get failure(): Error | undefined {
    return wasmFailure(this.output);
  }

  /** Starts loading the module from `source`, unless a load is under way or done. */
  init(source?: WasmSource<TInit>): Promise<TOutput> {
    ignoreRejection(source);

    if (this.output !== undefined) {
      return this.whenLoaded();
    }

    if (!this.loading || this.failed) {
      const loading = loadWasm(
        source ?? this.defaultSource?.(),
        this.initAsync,
        this.initSyncFn,
      ).then((output) => (this.output = output));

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
  initSync(source: { module: TSync } | TSync, duringLoad: "throw" | "allow" = "throw"): TOutput {
    if (this.output !== undefined) {
      const failure = this.failure;
      if (failure) {
        throw failure;
      }
      return this.output;
    }

    // wasm-bindgen would replace the instance a pending load finishes with, under any renderer
    // made in between.
    if (duringLoad === "throw" && this.loading && !this.failed) {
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

  /** Settles once the module has loaded, and rejects when nothing has started loading it. */
  whenLoaded(): Promise<TOutput> {
    const failure = this.failure;
    if (failure) {
      return Promise.reject(failure);
    }
    return this.loading ?? Promise.reject(new Error("Call init() before rendering"));
  }
}

/**
 * The fonts and memory of a wasm document renderer, such as a PDF renderer or a painter.
 *
 * @internal
 */
export class WasmRenderer<
  TFamily extends RegisteredFamilyLike,
  TInner extends WasmBinding<TFamily>,
> {
  private bound: { inner: TInner; fonts: FontRegistry<TFamily> } | undefined;
  private freed = false;

  constructor(
    private readonly module: {
      isLoaded(): boolean;
      whenLoaded(options?: WarningOptions): Promise<unknown>;
    },
    private readonly create: () => TInner,
  ) {
    if (module.isLoaded()) {
      this.bind();
    }
  }

  /** The renderer and its fonts, made once the module has loaded. */
  protected async ready(options?: Pick<SourceExtras, "fonts" | "signal" | "onWarning">): Promise<{
    inner: TInner;
    fonts: FontRegistry<TFamily>;
  }> {
    await untilAborted(Promise.all([this.load(options), options?.fonts]), options?.signal);

    return this.bind();
  }

  private async load(options?: WarningOptions): Promise<void> {
    this.live();
    await this.module.whenLoaded(options);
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

    const inner = this.create();

    this.bound = { inner, fonts: new FontRegistry(inner) };

    return this.bound;
  }

  /** Registers a font ahead of time, deduped against earlier registrations. */
  async registerFont(font: FontLoader): Promise<TFamily[]> {
    const { fonts } = await this.ready();

    return fonts.register(font);
  }

  /** Removes every face registered under the family `name`, returning whether it had any. */
  unregisterFont(family: RegisteredFamilyLike): boolean {
    return this.live()?.inner.unregisterFont(family.name) ?? false;
  }

  /** What the renderer's caches hold and how their lookups went since it was created. */
  cacheStats(): CacheStats {
    if (this.live() || this.module.isLoaded()) {
      return this.bind().inner.cacheStats();
    }

    const empty = { current: 0, hits: 0, misses: 0, evictions: 0 };

    return { memory: { current: 0, high: 0 }, images: empty, glyphs: empty, fonts: empty };
  }

  /** Removes every registered font, leaving the bundled fallback font. */
  clearFonts(): void {
    this.live()?.inner.clearFonts();
  }

  /** Releases the underlying wasm memory. */
  free(): void {
    this.freed = true;
    this.bound?.fonts.dispose();
    this.bound?.inner.free?.();
    this.bound = undefined;
  }

  /** Releases the underlying wasm memory at the end of a `using` block. */
  [Symbol.dispose](): void {
    this.free();
  }
}

/** `promise`, or a rejection with `signal`'s reason when it aborts first. */
async function untilAborted<T>(promise: Promise<T>, signal: AbortSignal | undefined): Promise<T> {
  if (!signal) {
    return promise;
  }

  let abort = () => {};
  const aborted = new Promise<never>((_, reject) => {
    abort = () => reject(signal.reason);
  });

  if (signal.aborted) {
    abort();
  }
  signal.addEventListener("abort", abort);

  try {
    return await Promise.race([aborted, promise]);
  } finally {
    signal.removeEventListener("abort", abort);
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
