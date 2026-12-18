import { describe, expect, mock, test } from "bun:test";
import { Renderer } from "../bundlers/node";

const renderer = new Renderer();
const html = `<style>.a { width: 4px; height: 4px; background-image: url(https://example.com/a.png) }</style><div class="a"></div>`;
const png = await renderer.render(
  { tagName: "div", style: "width: 2px; height: 2px; background-color: red" },
  { width: 2, height: 2 },
);

describe("a render", () => {
  test("fetches the images a stylesheet names and draws them as images it was given", async () => {
    const fetch = mock(async (_url: string) => new Response(png));
    const fetched = await renderer.render(html, { width: 4, height: 4, images: { fetch } });

    expect(fetch.mock.calls.map(([url]) => url)).toEqual(["https://example.com/a.png"]);

    const direct = await renderer.render(html, {
      width: 4,
      height: 4,
      images: [{ src: "https://example.com/a.png", data: png }],
    });

    expect(fetched).toEqual(direct);
  });

  test("reads a tree past what JSON carries once per render", async () => {
    let reads = 0;
    const counted = { tagName: "div", children: "hi" };

    Object.defineProperty(counted, "style", {
      enumerable: true,
      get: () => {
        reads++;

        return "color: red";
      },
    });

    const tree = {
      tagName: "div",
      children: [
        { tagName: "div", style: "display: none", children: "x".repeat(64 * 1024 + 1) },
        counted,
      ],
    };
    const read = () => renderer.render(tree, { width: 8, height: 8 });

    await read();
    expect(reads).toBe(1);

    await read();
    expect(reads).toBe(2);
  });
});
