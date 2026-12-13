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

    // A renderer that failed to start, such as on a font that failed to load, starts again next time.
    this.renderer ??= this.create(module).catch((error: unknown) => {
      this.renderer = undefined;

      throw error;
    });

    return this.renderer;
  }

  /** Releases the renderer, after which a render rejects. */
  dispose(): void {
    this.disposed = true;
    this.current?.free?.();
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
    }

    return renderer;
  }
}
