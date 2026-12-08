import { expect, test } from "bun:test";
import { render } from "../src";

const node = <div style={{ width: 4, height: 4 }} />;
const css = [
  "div { background: rgb(255, 0, 0); }",
  "@media (prefers-color-scheme: dark) { div { background: rgb(0, 0, 255); } }",
];
const raw = { width: 4, height: 4, format: "raw", css } as const;

test("colorScheme reaches the renderer", async () => {
  const light = await render(node, raw);
  const dark = await render(node, { ...raw, colorScheme: "dark" });

  expect(Array.from(light.slice(0, 4))).toEqual([255, 0, 0, 255]);
  expect(Array.from(dark.slice(0, 4))).toEqual([0, 0, 255, 255]);
});
