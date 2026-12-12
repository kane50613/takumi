import { afterAll, beforeAll, expect, test } from "bun:test";
import { logger, render, renderSvg } from "../src";

beforeAll(() => logger.configure({ handler: () => {} }));
afterAll(() => logger.configure({ handler: undefined }));

const options = { width: 20, height: 20 } as const;

test("report resolves to the output and the warnings the render gave", async () => {
  const { output, warnings } = await render(<div>中</div>, { ...options, report: true });

  expect(output).toBeInstanceOf(Uint8Array);
  expect(warnings.map(({ code }) => code)).toEqual(["missing-glyph"]);
});

test("without report the render resolves to its output alone", async () => {
  expect(await render(<div>a</div>, options)).toBeInstanceOf(Uint8Array);
});

test("renderSvg reports too", async () => {
  const { output, warnings } = await renderSvg(<div>中</div>, { ...options, report: true });

  expect(output).toStartWith("<svg");
  expect(warnings.map(({ code }) => code)).toEqual(["missing-glyph"]);
});
