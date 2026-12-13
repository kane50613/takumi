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
 * The renderer a set of render functions shares, created on the first render from the backend
 * `load` gives, with `fonts` registered for good.
 */
export class RendererProvider<TModule = never> {
  private readonly load: (module?: TModule) => Promise<Backend>;
  private readonly backend = new SharedLoad<Backend>();
  private readonly fonts: FontLoader[];
  private generation: Generation | undefined;
  /** The generations `configure` replaced that renders still use. */
  private readonly retired = new Set<Generation>();
  private options: RendererOptions | undefined;
  private disposed = false;

  constructor(load: (module?: TModule) => Promise<Backend>, fonts: FontLoader[] = []) {
    this.load = load;
    this.fonts = fonts;
  }

  /** Sets the options of the renderer the next {@link get} creates, starting a new one if one exists. */
  configure(options: RendererOptions): void {
    this.options = options;

    // Renders still waiting for or running on the renderer keep it.
    if (this.generation) {
      this.generation.retired = true;
      this.retired.add(this.generation);
      this.release(this.generation);
    }

    this.generation = undefined;
  }

  /** Drops what the renderer's cache holds of `kind`, or everything but font files. */
  clearCache(kind?: CacheKind): void {
    this.generation?.renderer?.clearCache(kind);
  }

  /** What the renderer's cache holds, none before the renderer exists. */
  cacheStats(): CacheStats | undefined {
    return this.generation?.renderer?.cacheStats();
  }

  get(module?: TModule): Promise<BackendRenderer> {
    return this.current(module).ready;
  }

  /** Runs `run` on the renderer, which stays in use until what `run` returns settles. */
  async use<T>(
    module: TModule | undefined,
    run: (renderer: BackendRenderer) => Promise<T>,
  ): Promise<T> {
    const generation = this.current(module);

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
  }

  /** The generation renders use now, starting its renderer on the first render. */
  private current(module?: TModule): Generation {
    if (this.disposed) {
      throw new Error("This renderer has been disposed");
    }

    if (!this.generation) {
      const generation = new Generation(this.create(module));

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

  private async create(module?: TModule): Promise<BackendRenderer> {
    // Read before the backend loads, since a `configure` meanwhile belongs to the next generation.
    const options = this.options;
    const backend = await this.backend.get(() => this.load(module));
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
