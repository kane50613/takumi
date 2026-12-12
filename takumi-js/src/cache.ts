import type { CacheKind, CacheKindStats, CacheOptions, CacheStats } from "@takumi-rs/core";
import type { RendererProvider } from "./backend/renderer";

const unused = (): CacheKindStats => ({ current: 0, hits: 0, misses: 0, evictions: 0 });

/** The cache of the renderer an entry point's `render` and other functions share. */
export type Cache = {
  /**
   * Sets the cache the shared renderer keeps. Called before the first render, it costs nothing:
   * the renderer that render creates takes it. Called later, the next render starts a new
   * renderer with it, so what the cache held starts empty.
   */
  configure(options: CacheOptions): void;
  /** What the shared renderer keeps and how often renders found it, all zero before the first render. */
  stats(): CacheStats;
  /** Drops what the shared renderer's cache holds of `kind`, or everything but font files. */
  clear(kind?: CacheKind): void;
};

/** The cache of `provider`'s renderer. */
export function createCache<TModule>(provider: RendererProvider<TModule>): Cache {
  return {
    configure(options: CacheOptions): void {
      provider.configure({ cache: options });
    },
    clear(kind?: CacheKind): void {
      provider.clearCache(kind);
    },
    stats(): CacheStats {
      return (
        provider.cacheStats() ?? {
          memory: { current: 0, high: 0 },
          images: unused(),
          glyphs: unused(),
          fonts: unused(),
        }
      );
    },
  };
}
