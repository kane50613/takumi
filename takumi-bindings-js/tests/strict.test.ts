import { afterAll, beforeAll, expect, test } from "bun:test";
import type * as errors from "../src/error";
import { isTakumiError, TakumiError } from "../src/error";
import { prepareSource, readSource, renderPrepared } from "../src/prepared";
import type { Node } from "../src/types";
import { logger } from "../src/warning";
import { fontBackend } from "./font-backend";

const node: Node = { type: "text", text: "中" };
const missing = () => ({
  output: { images: [], fonts: [], missingCharacters: ["中"] },
  warnings: [],
});
const render = () => ({ output: "png", warnings: [] });

beforeAll(() => logger.configure({ handler: () => {} }));
afterAll(() => logger.configure({ handler: undefined }));

test("rejects with the warnings strict names", async () => {
  const { fonts } = fontBackend();
  const prepared = await prepareSource(fonts, node, {}, { strict: ["missing-glyph"] }, missing);
  const error = await renderPrepared(fonts, prepared, {}, render).catch(
    (caught: unknown) => caught,
  );

  expect(error).toBeInstanceOf(TakumiError);

  if (!isTakumiError(error)) {
    throw new Error("the render did not reject with a TakumiError");
  }

  expect(error.code).toBe("warnings");
  expect(error.warnings?.map(({ code }) => code)).toEqual(["missing-glyph"]);
});

test("renders when strict names none of the warnings", async () => {
  const { fonts } = fontBackend();
  const prepared = await prepareSource(fonts, node, {}, { strict: ["unsupported-css"] }, missing);

  expect((await renderPrepared(fonts, prepared, {}, render)).output).toBe("png");
});

test("a render's own strict overrides the one the source was read with", async () => {
  const { fonts } = fontBackend();
  const prepared = await readSource(fonts, node, {}, { strict: true }, () => ({
    output: { images: [], fonts: [] },
    warnings: [{ code: "unsupported-css", message: "x" }],
  }));

  expect((await renderPrepared(fonts, prepared, { strict: false }, render)).output).toBe("png");
});

test("strict leaves the binding's options", async () => {
  const { fonts } = fontBackend();
  const prepared = await readSource(fonts, node, { width: 1 }, { strict: true }, () => ({
    output: { images: [], fonts: [] },
    warnings: [],
  }));
  let options: object | undefined;

  await renderPrepared(fonts, prepared, { strict: true }, (_source, given) => {
    options = given;

    return render();
  });

  expect(options).not.toHaveProperty("strict");
});

test("recognizes an error from another copy of the module", async () => {
  const copy: typeof errors = await import(`../src/error?copy=${Date.now()}`);
  const error = new copy.TakumiError("warnings", "from another copy");

  expect(error).not.toBeInstanceOf(TakumiError);
  expect(isTakumiError(error)).toBe(true);
  expect(isTakumiError(new Error("plain"))).toBe(false);
});
