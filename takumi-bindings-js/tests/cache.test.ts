import { describe, expect, test } from "bun:test";

import { createCache } from "../src/cache";
import { downloads } from "../src/fetch/store";
import type { CacheKind, CacheOptions, CacheStats } from "../src/types";

function target(stats?: CacheStats) {
  const calls: { configured: CacheOptions[]; cleared: (CacheKind | undefined)[] } = {
    configured: [],
    cleared: [],
  };

  return {
    calls,
    target: {
      configure: (options: CacheOptions) => calls.configured.push(options),
      clear: (kind?: CacheKind) => calls.cleared.push(kind),
      stats: () => stats,
    },
  };
}

describe("createCache", () => {
  test("configure hands the renderer its options and leaves the download store's out", () => {
    const { calls, target: renderer } = target();

    createCache(renderer).configure({ maxBytes: 1024, downloads: { maxBytes: 2048 } });
    expect(calls.configured).toEqual([{ maxBytes: 1024 }]);
    downloads.configure({});
  });

  test("configure leaves the renderer alone when it only resizes the download store", () => {
    const { calls, target: renderer } = target();

    createCache(renderer).configure({ downloads: { maxBytes: 2048 } });
    expect(calls.configured).toEqual([]);
    downloads.configure({});
  });

  test("clear reaches the renderer except for the download store's own kind", () => {
    const { calls, target: renderer } = target();
    const cache = createCache(renderer);

    cache.clear("images");
    cache.clear("downloads");
    cache.clear();
    expect(calls.cleared).toEqual(["images", undefined]);
  });

  test("stats is zero before the renderer exists, with the download store's beside it", () => {
    const { target: renderer } = target();
    const stats = createCache(renderer).stats();

    expect(stats.memory).toEqual({ current: 0, high: 0 });
    expect(stats.images).toEqual({ current: 0, hits: 0, misses: 0, evictions: 0 });
    expect(stats.downloads).toBeDefined();
  });
});
