import { expect, mock, test } from "bun:test";
import { prepareImages } from "../src/images";

const node = { type: "image", src: "https://example.com/image.png" } as const;

test("rejects an already-cancelled cache reader", async () => {
  const signal = AbortSignal.abort(new Error("cancelled"));
  const fetchCache = new Map([[node.src, Promise.resolve(new ArrayBuffer(1))]]);
  await expect(prepareImages({ node, fetchCache, signal })).rejects.toThrow("cancelled");
});

test.each(["abort", "timeout"])(
  "%s stops one cache reader without cancelling the shared download",
  async (mode) => {
    const download = Promise.withResolvers<Response>();
    const fetch = mock(() => download.promise);
    const fetchCache = new Map<string, Promise<ArrayBuffer>>();
    const first = prepareImages({ node, fetchCache, fetch, timeout: 0 });
    const controller = new AbortController();
    const second = prepareImages({
      node,
      fetchCache,
      signal: controller.signal,
      timeout: mode === "timeout" ? 10 : 0,
    });
    if (mode === "abort") controller.abort(new Error("cancelled"));
    try {
      await expect(
        Promise.race([second, Bun.sleep(200).then(() => "still waiting")]),
      ).rejects.toThrow(mode === "timeout" ? "timed out" : "cancelled");
    } finally {
      download.resolve(new Response(new Uint8Array([1, 2, 3])));
      expect(await first).toHaveLength(1);
    }
    expect(fetch).toHaveBeenCalledTimes(1);
    expect(fetchCache.has(node.src)).toBe(true);
    expect(await prepareImages({ node, fetchCache })).toHaveLength(1);
  },
);

test.each([false, true])(
  "a failed image only cancels unshared downloads (shared: %s)",
  async (shared) => {
    const failed = "https://example.com/failed.png";
    const idle = "https://example.com/idle.png";
    const download = Promise.withResolvers<Response>();
    const signals = new Map<string, AbortSignal>();
    const fetch = (url: string, init?: RequestInit) => {
      if (init?.signal) {
        signals.set(url, init.signal);
      }
      if (url === failed) {
        return Promise.reject(new Error("download failed"));
      }
      return download.promise;
    };
    const fetchCache = new Map<string, Promise<ArrayBuffer>>();
    const first = prepareImages({
      node,
      urls: [failed, idle],
      fetch,
      fetchCache,
    });
    const second = shared ? prepareImages({ node, fetch, fetchCache }) : undefined;
    try {
      await expect(first).rejects.toThrow("download failed");
      expect(signals.get(idle)?.aborted).toBe(true);
      expect(signals.get(node.src)?.aborted).toBe(!shared);
    } finally {
      download.resolve(new Response(new Uint8Array([1])));
      await second;
    }
  },
);
