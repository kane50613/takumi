import { type Cache, createCache, observeFonts, resolveFontLoaders } from "@takumi-rs/bindings-js";
import type { CacheKind, CacheStats, FontLoader, RendererOptions } from "@takumi-rs/core";
import { SharedLoad } from "./shared-load";
import type { Backend, BackendRenderer } from "./types";

/** A renderer one `configure` asked for, with the renders that use it. */
class Generation {
  readonly ready: Promise<BackendRenderer>;
  /** The renderer once created, which the cache reports on. */
  renderer: BackendRenderer | undefined;
  /** The provider holds one reference until reconfiguration or disposal. Each call holds another. */
  private references = 1;

  constructor(creating: Promise<BackendRenderer>) {
    this.ready = creating.then((renderer) => {
      this.renderer = renderer;

      return renderer;
    });
  }

  retain(): void {
    this.references++;
  }

  release(): void {
    if (--this.references === 0) {
      this.renderer?.free?.();
    }
  }
}

/**
 * The backend renderer a `Renderer`, or the functions every caller shares, renders on, created on
 * the first render from the backend `load` gives, with `fonts` registered for good.
 */
export class RendererProvider {
  /** The cache of the renderer, and of the one paint trees paint on when that is another. */
  readonly cache: Cache = createCache({
    configure: (options) => this.configure({ cache: options }),
    clear: (kind) => this.clearCache(kind),
    stats: () => this.cacheStats(),
  });
  private readonly load: () => Promise<Backend>;
  private readonly loadPainter: (() => Promise<Backend>) | undefined;
  private readonly backend = new SharedLoad<Backend>();
  private readonly fonts: FontLoader[];
  private generation: Generation | undefined;
  private options: RendererOptions | undefined;
  private disposed = false;
  private paintProvider: RendererProvider | undefined;

  /**
   * Paint trees paint on the backend `loadPainter` gives, with the same fonts and cache, when the
   * backend `load` gives cannot paint them.
   */
  constructor(
    load: () => Promise<Backend>,
    fonts: FontLoader[] = [],
    loadPainter?: () => Promise<Backend>,
  ) {
    this.load = load;
    this.fonts = [...fonts];
    this.loadPainter = loadPainter;
  }

  /** The provider paint trees paint on: this one, or one on the backend that can paint them. */
  painter(): RendererProvider {
    if (!this.loadPainter) {
      return this;
    }

    if (!this.paintProvider) {
      this.paintProvider = new RendererProvider(this.loadPainter, this.fonts);

      if (this.options) {
        this.paintProvider.configure(this.options);
      }

      if (this.disposed) {
        this.paintProvider.dispose();
      }
    }

    return this.paintProvider;
  }

  /** Starts the next call on a new renderer with these options. */
  configure(options: RendererOptions): void {
    this.options = options;
    this.paintProvider?.configure(options);
    this.releaseCurrent();
  }

  /** Drops what the renderer's cache holds of `kind`, or everything but font files. */
  private clearCache(kind?: CacheKind): void {
    this.generation?.renderer?.clearCache(kind);
    this.paintProvider?.clearCache(kind);
  }

  /** What the renderer's cache holds, none before the renderer exists. */
  private cacheStats(): CacheStats | undefined {
    return this.generation?.renderer?.cacheStats();
  }

  /**
   * Runs `run`, a call with `options`, on the renderer, which stays in use until what `run` returns
   * settles.
   */
  async use<T>(
    run: (renderer: BackendRenderer) => Promise<T>,
    options?: Parameters<typeof observeFonts>[0],
  ): Promise<T> {
    observeFonts(options);

    const generation = this.current();

    generation.retain();

    try {
      return await run(await generation.ready);
    } finally {
      generation.release();
    }
  }

  /** Registers `font` on the renderer in use and on each one after it. */
  async registerFont(font: FontLoader): Promise<void> {
    const registered = new Set<Generation>();
    let provider: RendererProvider | undefined = this;

    // A `configure` or a first `paint` meanwhile starts a renderer without the font, which then
    // needs it too. Renderers after this copy `fonts`, so a font that fails here stays out of it.
    while (provider) {
      registered.add(provider.current());
      await provider.use((renderer) => renderer.registerFont(font));
      provider = this.providers().find(
        ({ generation }) => generation && !registered.has(generation),
      );
    }

    for (const { fonts } of this.providers()) {
      fonts.push(font);
    }
  }

  /** This provider, and the one paint trees paint on when that is another. */
  private providers(): RendererProvider[] {
    return this.paintProvider ? [this, this.paintProvider] : [this];
  }

  /** Releases the renderer, after which a render rejects. */
  dispose(): void {
    this.disposed = true;

    this.releaseCurrent();
    this.paintProvider?.dispose();
  }

  private releaseCurrent(): void {
    this.generation?.release();
    this.generation = undefined;
  }

  /** The generation renders use now, starting its renderer on the first render. */
  private current(): Generation {
    if (this.disposed) {
      throw new Error("This renderer has been disposed");
    }

    if (!this.generation) {
      const generation = new Generation(this.create());

      // A renderer that failed to start, such as on a font that failed to load, starts again next
      // time, unless `configure` already started another.
      generation.ready.catch(() => {
        if (this.generation === generation) {
          this.releaseCurrent();
        }
      });

      this.generation = generation;
    }

    return this.generation;
  }

  private async create(): Promise<BackendRenderer> {
    // Read before the backend loads, since a `configure` meanwhile belongs to the next generation.
    const options = this.options;
    const [backend, fonts] = await Promise.allSettled([
      this.backend.get(this.load),
      // The generation must be visible before a user loader can call back into this provider.
      this.fonts.length ? Promise.resolve().then(() => resolveFontLoaders(this.fonts)) : this.fonts,
    ]);

    if (backend.status === "rejected") {
      throw backend.reason;
    }

    if (fonts.status === "rejected") {
      throw fonts.reason;
    }

    const renderer = new backend.value.Renderer(options);

    try {
      for (const font of fonts.value) {
        await renderer.registerFont(font);
      }

      if (this.disposed) {
        throw new Error("This renderer has been disposed");
      }

      return renderer;
    } catch (error) {
      renderer.free?.();
      throw error;
    }
  }
}
