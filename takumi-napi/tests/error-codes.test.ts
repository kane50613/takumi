import { expect, test } from "bun:test";
import { testErrorCodes } from "../../takumi-bindings-js/tests/binding/error-codes";
import { Renderer as RendererInternal } from "../index";
import { Renderer } from "../src/export";

testErrorCodes(Renderer);

// The font fails on the worker thread, past the task's `reject`.
test("a listed font that fails as a job loads it rejects with the font code", async () => {
  const renderer = new RendererInternal();
  const job = renderer.begin(
    "<p>a</p>",
    { width: 8, height: 8 },
    { fonts: [{ key: "broken", name: "Broken" }], fetch: false, fallbacks: false },
    "image",
  );

  await renderer.step(job, {}, []);

  const rejected = await renderer
    .step(job, { fonts: [{ index: 0, blob: 0 }] }, [new TextEncoder().encode("nope")])
    .then(
      () => undefined,
      (error: unknown) => error,
    );

  expect(rejected).toMatchObject({ code: "font" });
  expect(rejected).toMatchObject({ message: expect.not.stringContaining("\u001f") });
});
