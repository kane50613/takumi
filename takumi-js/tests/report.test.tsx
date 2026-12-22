import { expect, mock, test } from "bun:test";
import { measure, render, renderAnimation, type TakumiWarning } from "../src";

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

test("each report starts with its own JSX warnings", async () => {
  const node = <div style={{ color: "red;background:blue" }}>a</div>;
  const reports = await Promise.all([
    render(node, { ...options, format: "svg", report: true }),
    measure(node, { ...options, report: true }),
    renderAnimation([{ node, duration: 100 }], { ...options, fps: 10, report: true }),
  ]);

  for (const { warnings } of reports) {
    expect(warnings.map(({ code }) => code)).toEqual(["invalid-css"]);
  }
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
