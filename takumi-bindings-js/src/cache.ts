import { type DownloadsOptions, downloads } from "./fetch/store";
import type { CacheKind, CacheKindStats, CacheOptions, CacheStats } from "./types";

const unused = (): CacheKindStats => ({ current: 0, hits: 0, misses: 0, evictions: 0 });

/** The renderer's cache, plus the store fonts, images, and style sheets fetched by URL go through. */
export type SharedCacheOptions = CacheOptions & {
  /** The store downloads go through, which every entry point and renderer in the process shares. */
  downloads?: DownloadsOptions;
};

/** What the shared renderer and the download store hold, and how often renders found it. */
export type SharedCacheStats = CacheStats & {
  /** Downloaded fonts, images, and style sheets, by the URL they were requested at. */
  downloads: CacheKindStats;
};

/** A kind of data `cache.clear` drops. */
export type SharedCacheKind = CacheKind | "downloads";

/** The cache of a renderer, or of the one an entry point's functions share. */
export type Cache = {
  /**
   * Sets the cache the shared renderer keeps. Called before the first render, it costs nothing:
   * the renderer that render creates takes it. Called later, the next render starts a new
   * renderer with it, so what the cache held starts empty. `downloads` resizes the download
   * store in place.
   */
  configure(options: SharedCacheOptions): void;
  /** What the shared renderer and the download store keep, all zero before the first render. */
  stats(): SharedCacheStats;
  /** Drops what the cache holds of `kind`, or everything but font files. */
  clear(kind?: SharedCacheKind): void;
};

/** The renderer side of a {@link Cache}. */
export type CacheTarget = {
  /** Sets the cache the renderer keeps, starting it empty. */
  configure(options: CacheOptions): void;
  /** Drops what the renderer's cache holds of `kind`, or everything but font files. */
  clear(kind?: CacheKind): void;
  /** What the renderer's cache holds, or `undefined` before the renderer exists. */
  stats(): CacheStats | undefined;
};

/** The cache of the renderer `target` reaches, with the download store beside it. */
export function createCache(target: CacheTarget): Cache {
  return {
    configure({ downloads: downloadOptions, ...options }: SharedCacheOptions): void {
      if (downloadOptions) {
        downloads.configure(downloadOptions);
      }

      // A renderer starts empty when it is configured, which `downloads` alone does not ask for.
      if (!downloadOptions || Object.keys(options).length > 0) {
        target.configure(options);
      }
    },
    clear(kind?: SharedCacheKind): void {
      if (kind === undefined || kind === "downloads") {
        downloads.clear();
      }

      if (kind !== "downloads") {
        target.clear(kind);
      }
    },
    stats(): SharedCacheStats {
      const renderer = target.stats() ?? {
        memory: { current: 0, high: 0 },
        images: unused(),
        glyphs: unused(),
        fonts: unused(),
      };

      return { ...renderer, downloads: downloads.stats() };
    },
  };
}
