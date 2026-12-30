import { afterAll, describe, expect, it } from "bun:test";
import { Renderer } from "../bundlers/node";

describe("HTML sources", () => {
  const renderer = new Renderer();

  afterAll(() => renderer.free());

  it("counts anonymous table boxes toward the layout depth limit", async () => {
    const boxes = (
      await Bun.file(new URL("../../takumi/tests/fixtures/nesting.txt", import.meta.url)).text()
    )
      .trim()
      .split(/\r?\n/);
    const options = { width: 32, height: 32 };
    const draw = async (html: string) => {
      const raw = await renderer.render(html, { ...options, format: "raw" });
      expect(raw.byteLength).toBe(32 * 32 * 4);
    };
    const nested = (kinds: string[], depth: number) => {
      let html = "x";
      while (depth > 0) {
        for (const kind of kinds) {
          html = kind.replace("{}", html);
          if (--depth === 0) {
            break;
          }
        }
      }
      return html;
    };
    for (const box of boxes) {
      const html = nested([box], 191);
      if (box.includes("table")) {
        await expect(draw(html)).rejects.toThrow(/nest deeper/);
        await draw(nested([box], 64));
      } else {
        await draw(html);
      }
    }
    await draw(nested(boxes, 96));
    const tables = nested(['<div style="display:inline-table">{}</div>'], 65);
    await expect(renderer.measure(tables, options)).rejects.toThrow(/nest deeper/);
    await expect(renderer.renderSvg(tables, options)).rejects.toThrow(/nest deeper/);
    await draw(
      `<svg width="32" height="32">${"<g>".repeat(190)}<rect width="8" height="8"/>${"</g>".repeat(190)}</svg>`,
    );
  });

  it("sizes query containers again after hiding a deep table", async () => {
    const deep = '<div style="display:inline-table">'.repeat(65) + "x" + "</div>".repeat(65);
    const css = `<style>
      .container { container-type: inline-size }
      .bar { height: 8px; background: red }
      @container (min-width: 16px) {
        .deep { display: none }
        .bar { background: lime }
      }
    </style>`;
    const hidden = `<div class="container"><div class="deep">${deep}</div></div>`;
    const bar = '<div class="container"><div class="bar"></div></div>';
    const draw = (html: string) =>
      renderer.render(css + html, { width: 32, height: 32, format: "raw" });
    const expected = await draw(bar);
    expect(Array.from(expected.subarray(0, 4))).toEqual([0, 255, 0, 255]);
    for (const html of [hidden + bar, bar + hidden]) {
      expect(await draw(html)).toEqual(expected);
    }
  });

  const firstPixel = async (html: string, css: string[]) => {
    const raw = await renderer.render(html, { width: 4, height: 4, format: "raw", css });

    return Array.from(raw.subarray(0, 4));
  };

  it("applies <style> after the css option", async () => {
    const pixel = await firstPixel(
      "<style>div { background-color: rgb(0, 0, 255) }</style><div></div>",
      ["div { width: 4px; height: 4px; background-color: rgb(255, 0, 0) }"],
    );

    expect(pixel).toEqual([0, 0, 255, 255]);
  });

  it("keeps the deprecated stylesheets option", async () => {
    const measured = await renderer.measure("<div></div>", {
      stylesheets: ["div { width: 20px; height: 10px }"],
    });

    expect([measured.width, measured.height]).toEqual([20, 10]);
  });

  it("parses inline styles and attributes", async () => {
    const measured = await renderer.measure('<div style="width: 30px; height: 12px">&amp;</div>');

    expect([measured.width, measured.height]).toEqual([30, 12]);
  });
});
