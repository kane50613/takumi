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

/**
 * The renderers of one backend: the one an entry's top-level functions share, and each one its
 * `createRenderer` made, which the PDF and paint entries of that backend render on too.
 *
 * @internal
 */
export class Renderers<TModule = never> {
  /** The renderer the top-level functions share. */
  readonly shared: RendererProvider<TModule>;
  private readonly created = new WeakMap<
    object,
    { provider: RendererProvider<TModule>; module: TModule | undefined }
  >();

  constructor(private readonly load: (module?: TModule) => Promise<Backend>) {
    this.shared = new RendererProvider(load);
  }

  /** The provider of a renderer of its own, with `fonts` registered for good. */
  provider(fonts?: FontLoader[]): RendererProvider<TModule> {
    return new RendererProvider(this.load, fonts);
  }

  /** Records `renderer`, which renders on `provider` with the binary `module`. */
  adopt(renderer: object, provider: RendererProvider<TModule>, module: TModule | undefined): void {
    this.created.set(renderer, { provider, module });
  }

  /**
   * Runs `run` on `renderer`, which this backend's `createRenderer` made, else on the shared
   * renderer with the binary `module`.
   */
  use<T>(
    renderer: object | undefined,
    module: TModule | undefined,
    run: (renderer: BackendRenderer) => Promise<T>,
  ): Promise<T> {
    if (!renderer) {
      return this.shared.use(module, run);
    }

    const created = this.created.get(renderer);

    if (!created) {
      return Promise.reject(
        new TypeError(
          "Pass a renderer from createRenderer of the same backend: takumi-js for takumi-js/pdf, takumi-js/wasm for takumi-js/wasm/pdf and takumi-js/paint",
        ),
      );
    }

    return created.provider.use(created.module, run);
  }
}
