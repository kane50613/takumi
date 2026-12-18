import { type Cache, createCache, type SharedCacheOptions } from "@takumi-rs/bindings-js";
import type { FontLoader } from "@takumi-rs/core";
import type { RendererProvider } from "./backend/renderer";
import { createTakumi, type RendererChoice, type Takumi } from "./render";

/** Options for {@link createRenderer}. */
export type RendererOptions = {
  /** The cache the renderer keeps across renders, as `cache.configure` sets it. */
  cache?: SharedCacheOptions;
  /** Fonts every render can use, registered once the renderer starts and kept until it is disposed. */
  fonts?: FontLoader[];
};

/** A renderer that owns its fonts, cache, and memory, apart from the one `render` shares. */
export type Renderer<TChoice extends RendererChoice> = Takumi<TChoice> & {
  /** The renderer's cache. */
  readonly cache: Cache;
  /** Releases the renderer's fonts and memory. A render after this rejects. */
  dispose(): void;
  [Symbol.dispose](): void;
};

/**
 * The render functions and cache of `provider`, whose backend each render picks with `module`.
 *
 * @internal
 */
export function rendererOf<TChoice extends RendererChoice, TModule>(
  provider: RendererProvider<TModule>,
  module: (choice: TChoice | undefined) => TModule | undefined,
  options: RendererOptions = {},
): Renderer<TChoice> {
  const cache = createCache({
    configure: (options) => provider.configure({ cache: options }),
    clear: (kind) => provider.clearCache(kind),
    stats: () => provider.cacheStats(),
  });

  if (options.cache) {
    cache.configure(options.cache);
  }

  const dispose = () => provider.dispose();

  return {
    ...createTakumi<TChoice>((choice, run) => provider.use(module(choice), run)),
    cache,
    dispose,
    [Symbol.dispose]: dispose,
  };
}
