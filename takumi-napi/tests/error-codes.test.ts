import { expect, test } from "bun:test";
import { testErrorCodes } from "../../takumi-bindings-js/tests/binding/error-codes";
import { Renderer as RendererInternal } from "../index";
import { Renderer } from "../src/export";

testErrorCodes(Renderer);

// The magic number passes on the worker thread, and the missing tables fail on the JavaScript
// thread, past the task's `reject`.
test("a font file that fails as it is handed over rejects with the font code", async () => {
  const renderer = new RendererInternal();
  const lease = renderer.leaseFonts();
  const rejected = await renderer
    .cacheFontFile("https://example.com/a.ttf", new Uint8Array([0, 1, 0, 0]), lease)
    .then(
      () => undefined,
      (error: unknown) => error,
    );

  expect(rejected).toMatchObject({ code: "font" });
  expect(rejected).toMatchObject({ message: expect.not.stringContaining("\u001f") });
});
