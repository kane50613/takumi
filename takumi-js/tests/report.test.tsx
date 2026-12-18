import { expect, mock, test } from "bun:test";
import { render, type TakumiWarning } from "../src";

const onWarning = (_warning: TakumiWarning) => {};
const options = { width: 20, height: 20, onWarning };

test("report resolves to the output and the warnings the render gave", async () => {
  const { output, warnings } = await render(<div>中</div>, { ...options, report: true });

  expect(output).toBeInstanceOf(Uint8Array);
  expect(warnings.map(({ code }) => code)).toEqual(["missing-glyph"]);
});

test("without report the render resolves to its output alone", async () => {
  expect(await render(<div>a</div>, options)).toBeInstanceOf(Uint8Array);
});

test("an SVG render reports too", async () => {
  const { output, warnings } = await render(<div>中</div>, {
    ...options,
    format: "svg",
    report: true,
  });

  expect(output).toStartWith("<svg");
  expect(warnings.map(({ code }) => code)).toEqual(["missing-glyph"]);
});

test("onWarning receives each warning instead of the console", async () => {
  const received = mock((_warning: TakumiWarning) => {});

  await render(<div>中</div>, { ...options, onWarning: received });

  expect(received.mock.calls.map(([warning]) => warning.code)).toEqual(["missing-glyph"]);
});
