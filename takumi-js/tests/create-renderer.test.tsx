import { expect, test } from "bun:test";
import { createRenderer, render } from "../src";

const mono = await Bun.file("../assets/fonts/geist/GeistMono[wght].woff2").arrayBuffer();
const options = { width: 120, height: 40, onWarning: () => {} };
const text = <div style={{ fontFamily: "Mono", fontSize: 24 }}>Mono</div>;

test("draws with the fonts it was created with", async () => {
  const renderer = createRenderer({ fonts: [{ name: "Mono", data: mono }] });

  expect(await renderer.render(text, options)).toEqual(
    await render(text, { ...options, fonts: [{ name: "Mono", data: mono }] }),
  );
  renderer.dispose();
});

test("keeps a cache of its own", async () => {
  const renderer = createRenderer();

  await renderer.render(text, options);

  expect(renderer.cache.stats().glyphs.current).toBeGreaterThan(0);
  renderer.cache.clear("glyphs");
  expect(renderer.cache.stats().glyphs.current).toBe(0);
  renderer.dispose();
});

test("renders SVG with format svg", async () => {
  using renderer = createRenderer();

  expect(await renderer.render(text, { ...options, format: "svg" })).toStartWith("<svg");
});

test("rejects a render once disposed", async () => {
  const renderer = createRenderer();

  renderer.dispose();

  await expect(renderer.render(text, options)).rejects.toThrow("disposed");
});
