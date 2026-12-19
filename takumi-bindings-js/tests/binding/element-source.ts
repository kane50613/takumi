import { describe, expect, test } from "bun:test";
import type { BindingRenderer } from "./cache";

/** An element tree and the HTML it stands for. */
const cases: [name: string, element: unknown, html: string][] = [
  [
    "styled text",
    {
      tag: "div",
      style: "width: 64px; height: 32px; background: #123456; color: white",
      children: ["Hi ", { tag: "b", children: "there" }],
    },
    '<div style="width: 64px; height: 32px; background: #123456; color: white">Hi <b>there</b></div>',
  ],
  [
    "a style element",
    [
      { tag: "style", children: "p { margin: 0; color: rgb(200, 0, 0) }" },
      { tag: "p", attrs: { id: "x" }, children: "red" },
    ],
    '<style>p { margin: 0; color: rgb(200, 0, 0) }</style><p id="x">red</p>',
  ],
  [
    "inline svg",
    {
      tag: "svg",
      attrs: { viewBox: "0 0 2 2", width: 32, height: 32 },
      children: { tag: "rect", attrs: { width: 1, height: 1, fill: "red" } },
    },
    '<svg viewBox="0 0 2 2" width="32" height="32"><rect width="1" height="1" fill="red"></rect></svg>',
  ],
];

/** Runs the element tree suite against a binding's `Renderer`. */
export function testElementSource(Renderer: BindingRenderer): void {
  describe("element trees", () => {
    for (const [name, element, html] of cases) {
      test(`${name} renders as its HTML does`, async () => {
        const renderer = new Renderer();
        const options = { width: 64, height: 32 };

        expect(await renderer.render(element, options)).toEqual(
          await renderer.render(html, options),
        );
      });
    }

    test("an element with an empty tag rejects", async () => {
      const renderer = new Renderer();

      await expect(
        renderer.render({ tag: "", children: ["x"] }, { width: 8, height: 8 }),
      ).rejects.toThrow(/missing field `tag`/);
    });
  });
}
