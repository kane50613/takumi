import type { CacheKind, CacheStats, FontLoader, RendererOptions } from "@takumi-rs/core";
import { SharedLoad } from "./shared-load";
import type { Backend, BackendRenderer } from "./types";

/**
 * The renderer a set of render functions shares, created on the first render from the backend
 * `load` gives, with `fonts` registered for good.
 */
export class RendererProvider<TModule = never> {
  private readonly load: (module?: TModule) => Promise<Backend>;
  private readonly backend = new SharedLoad<Backend>();
  private readonly fonts: FontLoader[];
  private renderer: Promise<BackendRenderer> | undefined;
  private current: BackendRenderer | undefined;
  /** The renderers `configure` replaced, each freed once no render uses it or on `dispose`. */
  private readonly retired = new Set<BackendRenderer>();
  /** How many renders use each renderer now. */
  private readonly active = new Map<BackendRenderer, number>();
  private options: RendererOptions | undefined;
  private disposed = false;
  /** Counts the renderers asked for, so a creation that `configure` overtook does not become current. */
  private generation = 0;

  constructor(load: (module?: TModule) => Promise<Backend>, fonts: FontLoader[] = []) {
    this.load = load;
    this.fonts = fonts;
  }

  /** Sets the options of the renderer the next {@link get} creates, starting a new one if one exists. */
  configure(options: RendererOptions): void {
    this.options = options;

    // Renders still running keep the renderer they started with.
    if (this.current) {
      this.retire(this.current);
    }

    this.renderer = undefined;
    this.current = undefined;
    this.generation++;
  }

  /** Drops what the renderer's cache holds of `kind`, or everything but font files. */
  clearCache(kind?: CacheKind): void {
    this.current?.clearCache(kind);
  }

  /** What the renderer's cache holds, none before the renderer exists. */
  cacheStats(): CacheStats | undefined {
    return this.current?.cacheStats();
  }

  async get(module?: TModule): Promise<BackendRenderer> {
    if (this.disposed) {
      throw new Error("This renderer has been disposed");
    }

    if (!this.renderer) {
      // A renderer that failed to start, such as on a font that failed to load, starts again next
      // time, unless `configure` already started another.
      const starting = this.create(module).catch((error: unknown) => {
        if (this.renderer === starting) {
          this.renderer = undefined;
        }

        throw error;
      });

      this.renderer = starting;
    }

    return this.renderer;
  }

  /** Runs `run` on the renderer, which stays in use until what `run` returns settles. */
  async use<T>(
    module: TModule | undefined,
    run: (renderer: BackendRenderer) => Promise<T>,
  ): Promise<T> {
    const renderer = await this.get(module);

    this.active.set(renderer, (this.active.get(renderer) ?? 0) + 1);

    try {
      return await run(renderer);
    } finally {
      const left = (this.active.get(renderer) ?? 1) - 1;

      if (left > 0) {
        this.active.set(renderer, left);
      } else {
        this.active.delete(renderer);
        this.freeRetired(renderer);
      }
    }
  }

  /** Marks `renderer` replaced, freeing it now when no render uses it. */
  private retire(renderer: BackendRenderer): void {
    this.retired.add(renderer);
    this.freeRetired(renderer);
  }

  /** Frees `renderer` if it was replaced and no render uses it. */
  private freeRetired(renderer: BackendRenderer): void {
    if (this.retired.has(renderer) && !this.active.has(renderer)) {
      this.retired.delete(renderer);
      renderer.free?.();
    }
  }

  /** Releases the renderer, after which a render rejects. */
  dispose(): void {
    this.disposed = true;

    for (const renderer of [...this.retired, this.current]) {
      renderer?.free?.();
    }

    this.retired.clear();

    this.renderer = undefined;
    this.current = undefined;
  }

  private async create(module?: TModule): Promise<BackendRenderer> {
    const generation = this.generation;
    const backend = await this.backend.get(() => this.load(module));
    const renderer = new backend.Renderer(this.options);
    const registered = await Promise.allSettled(
      this.fonts.map((font) => renderer.registerFont(font)),
    );
    const failed = registered.find((result) => result.status === "rejected");

    if (failed || this.disposed) {
      renderer.free?.();

      throw failed ? failed.reason : new Error("This renderer has been disposed");
    }

    // A creation `configure` overtook serves the renders that asked for it, and is not the one
    // the cache reports on.
    if (generation === this.generation) {
      this.current = renderer;
    } else {
      this.retire(renderer);
    }

    return renderer;
  }
}
