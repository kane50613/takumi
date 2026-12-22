import { expect, mock, test } from "bun:test";
import {
  measure,
  measurePdf,
  paint,
  render,
  renderAnimation,
  renderPdf,
  type TakumiWarning,
} from "../src";

const size = { width: 20, height: 20 };

test("onWarning receives each warning instead of the console", async () => {
  const received = mock((_warning: TakumiWarning) => {});

  await render(<div>中</div>, { ...size, onWarning: received });
  await render(<div>中</div>, { ...size, format: "svg", onWarning: received });

  expect(received.mock.calls.map(([warning]) => warning.code)).toEqual([
    "missing-glyph",
    "missing-glyph",
  ]);
});

test("onWarning receives the warnings of converting JSX", async () => {
  const node = <div style={{ color: "red;background:blue" }}>a</div>;
  const codes: string[] = [];
  const options = { ...size, onWarning: ({ code }: TakumiWarning) => codes.push(code) };

  await render(node, options);
  await measure(node, options);
  await renderAnimation([{ node, duration: 100 }], { ...options, fps: 10 });
  await renderPdf(node, { header: node, onWarning: options.onWarning });
  await measurePdf(node, { onWarning: options.onWarning });
  await paint(node, options);

  expect(codes).toEqual(Array.from({ length: 7 }, () => "invalid-css"));
});

test("what onWarning throws rejects the render", async () => {
  const refused = new Error("refused");
  const onWarning = ({ code }: TakumiWarning) => {
    if (code === "missing-glyph") {
      throw refused;
    }
  };
  const caught = (error: unknown) => error;

  expect(await render(<div>中</div>, { ...size, onWarning }).catch(caught)).toBe(refused);
  expect(await measure(<div>中</div>, { ...size, onWarning }).catch(caught)).toBe(refused);
  expect(await render(<div>a</div>, { ...size, onWarning })).toBeInstanceOf(Uint8Array);
  expect(await renderPdf("<p>中</p>", { uncoveredText: "blank", onWarning }).catch(caught)).toBe(
    refused,
  );
});
