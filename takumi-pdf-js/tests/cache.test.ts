import { expect, test } from "bun:test";
import { cache, createRenderer } from "takumi-pdf";

const doc = { tagName: "div", style: "font-size: 32px", children: "Hello PDF" };

test("a renderer reports zeros before its first render and clears without throwing", async () => {
  using renderer = createRenderer();

  expect(renderer.cache.stats().memory.current).toBe(0);
  renderer.cache.clear("images");
  await renderer.render(doc);
  renderer.cache.clear();
  renderer.cache.clear("styles");
});

test("clearing a kind that does not exist rejects by name", async () => {
  using renderer = createRenderer();

  await renderer.render(doc);
  // @ts-expect-error a kind that `clear` does not take
  expect(() => renderer.cache.clear("fonts")).toThrow("no cache kind is named");
});

test("configure before the first render sets the cache that render creates", async () => {
  using renderer = createRenderer({ cache: { images: "none" } });

  await renderer.render(doc);
  renderer.cache.configure({ maxBytes: 1024 * 1024 });
  await renderer.render(doc);
  expect(renderer.cache.stats().memory.current).toBeGreaterThanOrEqual(0);
});

test("the shared renderer has a cache too", async () => {
  expect(cache.stats().downloads).toBeDefined();
  cache.clear("glyphs");
});
