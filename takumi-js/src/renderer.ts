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
export type Renderer<TChoice extends RendererChoice> = Takumi<TChoice> & Owned;

/** What a caller owns with a renderer: its cache, and `dispose`, which releases it. */
export type Owned = {
  /** The renderer's cache. */
  readonly cache: Cache;
  /** Releases the renderer's fonts and memory. A render after this rejects. */
  dispose(): void;
  [Symbol.dispose](): void;
};

/**
 * The cache and disposal of the renderer `provider` gives, with `options.cache` applied.
 *
 * @internal
 */
export function ownedBy<TModule>(
  provider: RendererProvider<TModule>,
  options: RendererOptions = {},
): Owned {
  const cache = createCache({
    configure: (options) => provider.configure({ cache: options }),
    clear: (kind) => provider.clearCache(kind),
    stats: () => provider.cacheStats(),
  });

  if (options.cache) {
    cache.configure(options.cache);
  }

  const dispose = () => provider.dispose();

  return { cache, dispose, [Symbol.dispose]: dispose };
}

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
  return {
    ...createTakumi<TChoice>((choice, run) => provider.use(module(choice), run)),
    ...ownedBy(provider, options),
  };
}
