import { type Cache, createCache } from "@takumi-rs/bindings-js";
import type { CacheKind, CacheStats, FontLoader, RendererOptions } from "@takumi-rs/core";
import { SharedLoad } from "./shared-load";
import type { Backend, BackendRenderer } from "./types";

/** A renderer one `configure` asked for, with the renders that use it. */
class Generation {
  readonly ready: Promise<BackendRenderer>;
  /** The renderer once created, which the cache reports on. */
  renderer: BackendRenderer | undefined;
  /** How many renders wait for or run on the renderer. */
  users = 0;
  /** Whether `configure` replaced it, so it is freed once no render uses it. */
  retired = false;

  constructor(creating: Promise<BackendRenderer>) {
    this.ready = creating.then((renderer) => {
      this.renderer = renderer;

      return renderer;
    });
  }

  /** Frees the renderer now, or once created when it is still on its way. */
  free(): void {
    if (this.renderer) {
      this.renderer.free?.();
    } else {
      this.ready.then(
        (renderer) => renderer.free?.(),
        () => {},
      );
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
  /** The generations `configure` replaced that renders still use. */
  private readonly retired = new Set<Generation>();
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
    this.fonts = fonts;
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

  /** Sets the options of the renderer the next {@link get} creates, starting a new one if one exists. */
  configure(options: RendererOptions): void {
    this.options = options;
    this.paintProvider?.configure(options);

    // Renders still waiting for or running on the renderer keep it.
    if (this.generation) {
      this.generation.retired = true;
      this.retired.add(this.generation);
      this.release(this.generation);
    }

    this.generation = undefined;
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

  get(): Promise<BackendRenderer> {
    return this.current().ready;
  }

  /** Runs `run` on the renderer, which stays in use until what `run` returns settles. */
  async use<T>(run: (renderer: BackendRenderer) => Promise<T>): Promise<T> {
    const generation = this.current();

    generation.users++;

    try {
      return await run(await generation.ready);
    } finally {
      generation.users--;
      this.release(generation);
    }
  }

  /** Releases the renderer, after which a render rejects. */
  dispose(): void {
    this.disposed = true;

    for (const generation of [...this.retired, this.generation]) {
      generation?.free();
    }

    this.retired.clear();
    this.generation = undefined;
    this.paintProvider?.dispose();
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
          this.generation = undefined;
        }
      });

      this.generation = generation;
    }

    return this.generation;
  }

  /** Frees a replaced generation's renderer once no render uses it. */
  private release(generation: Generation): void {
    if (generation.retired && generation.users === 0 && this.retired.delete(generation)) {
      generation.free();
    }
  }

  private async create(): Promise<BackendRenderer> {
    // Read before the backend loads, since a `configure` meanwhile belongs to the next generation.
    const options = this.options;
    const backend = await this.backend.get(this.load);
    const renderer = new backend.Renderer(options);
    const registered = await Promise.allSettled(
      this.fonts.map((font) => renderer.registerFont(font)),
    );
    const failed = registered.find((result) => result.status === "rejected");

    if (failed || this.disposed) {
      renderer.free?.();

      throw failed ? failed.reason : new Error("This renderer has been disposed");
    }

    return renderer;
  }
}
