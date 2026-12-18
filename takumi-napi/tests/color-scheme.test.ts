import { describe, expect, test } from "bun:test";
import { container } from "@takumi-rs/bindings-js/nodes";
import { Renderer } from "../src/export";

const renderer = new Renderer();
const node = container({ tagName: "div", style: { width: 4, height: 4 } });
const css = [
  "div { background: rgb(255, 0, 0); }",
  "@media (prefers-color-scheme: dark) { div { background: rgb(0, 0, 255); } }",
];
const raw = { width: 4, height: 4, format: "raw", css } as const;

describe("colorScheme", () => {
  test("matches prefers-color-scheme: light by default", async () => {
    const pixels = await renderer.render(node, raw);

    expect(Array.from(pixels.subarray(0, 4))).toEqual([255, 0, 0, 255]);
  });

  test("matches prefers-color-scheme: dark under dark", async () => {
    const pixels = await renderer.render(node, { ...raw, colorScheme: "dark" });

    expect(Array.from(pixels.subarray(0, 4))).toEqual([0, 0, 255, 255]);
  });

  test("picks light-dark()'s second color under dark", async () => {
    const pixels = await renderer.render(node, {
      ...raw,
      css: ["div { color-scheme: light dark; background: light-dark(red, rgb(0, 255, 0)); }"],
      colorScheme: "dark",
    });

    expect(Array.from(pixels.subarray(0, 4))).toEqual([0, 255, 0, 255]);
  });

  test("reaches an SVG render", async () => {
    const svg = await renderer.renderSvg(node, { width: 4, height: 4, css, colorScheme: "dark" });

    expect(svg).toContain(`fill="#00f"`);
  });

  test("reaches every scene of an animation", async () => {
    const animation = (colorScheme: "light" | "dark") =>
      renderer.renderAnimation({
        width: 4,
        height: 4,
        css,
        colorScheme,
        format: "webp",
        fps: 10,
        scenes: [{ node, durationMs: 100 }],
      });

    expect(await animation("dark")).not.toEqual(await animation("light"));
  });
});
