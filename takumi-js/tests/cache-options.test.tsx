import { expect, test } from "bun:test";
import { cache, render } from "../src";

const box = <div style={{ width: 10, height: 10 }} className="box" />;
const options = { width: 10, height: 10, css: ".box { background: rgb(255, 0, 0); }" };

test("cache.stats reports the shared renderer after its first render", async () => {
  await render(box, options);

  expect(cache.stats().memory.current).toBeGreaterThan(0);
});

test("cache.configure starts a renderer that keeps the new cache", async () => {
  await render(box, options);
  cache.configure({ maxBytes: 0 });

  expect(cache.stats().memory.current).toBe(0);

  await render(box, options);

  expect(cache.stats().images.current).toBe(0);
  cache.configure({});
});

test("cache.clear drops one kind, and everything but font files without one", async () => {
  await render(box, options);

  const before = cache.stats().memory.current;

  cache.clear("styles");

  expect(cache.stats().memory.current).toBeLessThan(before);

  cache.clear();

  expect(cache.stats().images.current).toBe(0);
  expect(cache.stats().glyphs.current).toBe(0);
});

test("cache.clear before the first render does nothing", () => {
  cache.configure({});

  expect(() => cache.clear("images")).not.toThrow();
});

test("cache reports and clears the download store beside the renderer", () => {
  cache.configure({ downloads: { maxBytes: 1024 } });

  expect(cache.stats().downloads).toEqual(expect.objectContaining({ current: expect.any(Number) }));

  cache.clear("downloads");

  expect(cache.stats().downloads.current).toBe(0);

  cache.configure({ downloads: {} });
});
