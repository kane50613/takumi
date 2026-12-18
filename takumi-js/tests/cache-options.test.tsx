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
