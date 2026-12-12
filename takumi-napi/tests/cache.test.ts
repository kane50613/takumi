import { expect, test } from "bun:test";
import { testCache } from "../../takumi-bindings-js/tests/binding/cache";
import { Renderer } from "../src/export";

testCache(Renderer);

test("clearCache drops a kind and rejects one it does not know", async () => {
  const renderer = new Renderer();

  await renderer.render("<div style='width: 4px; height: 4px; background: red'>a</div>", {
    width: 4,
    height: 4,
  });
  renderer.clearCache("glyphs");

  expect(renderer.cacheStats().glyphs.current).toBe(0);
  expect(() => renderer.clearCache(JSON.parse('"everything"'))).toThrow(
    'no cache kind is named "everything"',
  );
});
