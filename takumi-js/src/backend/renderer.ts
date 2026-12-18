import type { CacheKind, CacheStats, RendererOptions } from "@takumi-rs/core";
import { SharedLoad } from "./shared-load";
import type { Backend, BackendRenderer } from "./types";

/** The renderer an entry point's functions share, created on the first render from the backend `load` gives. */
export class RendererProvider<TModule = never> {
  private readonly load: (module?: TModule) => Promise<Backend>;
  private readonly backend = new SharedLoad<Backend>();
  private renderer: BackendRenderer | undefined;
  private options: RendererOptions | undefined;

  constructor(load: (module?: TModule) => Promise<Backend>) {
    this.load = load;
  }

  /** Sets the options of the renderer the next {@link get} creates, starting a new one if one exists. */
  configure(options: RendererOptions): void {
    this.options = options;
    // Renders still running keep the renderer they started with.
    this.renderer = undefined;
  }

  /** Drops what the renderer's cache holds of `kind`, or everything but font files. */
  clearCache(kind?: CacheKind): void {
    this.renderer?.clearCache(kind);
  }

  /** What the renderer's cache holds, none before the renderer exists. */
  cacheStats(): CacheStats | undefined {
    return this.renderer?.cacheStats();
  }

  async get(module?: TModule): Promise<BackendRenderer> {
    const backend = await this.backend.get(() => this.load(module));

    return (this.renderer ??= new backend.Renderer(this.options));
  }
}
