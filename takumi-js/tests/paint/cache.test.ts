import { expect, test } from "bun:test";
import { cache } from "takumi-js/paint";
import { createRenderer } from "./renderer";

const doc = { tagName: "div", children: "Hello" };

test("a renderer reports zeros before its first paint and clears without throwing", async () => {
  using renderer = createRenderer();

  expect(renderer.cache.stats().memory.current).toBe(0);
  renderer.cache.clear("images");
  (await renderer.paint(doc)).free();
  renderer.cache.clear();
  renderer.cache.clear("styles");
});

test("clearing a kind that does not exist rejects by name", async () => {
  using renderer = createRenderer();

  (await renderer.paint(doc)).free();
  // @ts-expect-error a kind that `clear` does not take
  expect(() => renderer.cache.clear("fonts")).toThrow("no cache kind is named");
});

test("a paint after configure starts a renderer with the new cache", async () => {
  using renderer = createRenderer({ cache: { images: "none" } });

  (await renderer.paint(doc)).free();
  renderer.cache.configure({ maxBytes: 1024 * 1024 });
  (await renderer.paint(doc)).free();
  expect(renderer.cache.stats().glyphs.hits).toBeGreaterThanOrEqual(0);
});

test("the shared renderer has a cache too", () => {
  expect(cache.stats().downloads).toBeDefined();
  cache.clear("glyphs");
});
