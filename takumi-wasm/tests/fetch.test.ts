import { describe, expect, mock, test } from "bun:test";
import { readFile } from "node:fs/promises";
import { join } from "node:path";
import { Renderer } from "../bundlers/node";

const fontBytes = await readFile(
  join(import.meta.dir, "../../assets/fonts/geist/Geist[wght].woff2"),
);

const renderer = new Renderer();
const png = await renderer.render(
  { tagName: "div", style: "width: 2px; height: 2px; background-color: red" },
  { width: 2, height: 2 },
);

/** A fetch that answers every URL with `png`, recording the URLs. */
const fetchPng = () => mock(async (_url: string) => new Response(png));

const fetched = (fetch: ReturnType<typeof fetchPng>) => fetch.mock.calls.map(([url]) => url).sort();

describe("a render fetches", () => {
  test("the images left after the cascade", async () => {
    const html = `<style>
      .bg { background-image: url(https://example.com/bg.png) }
      .hidden { display: none }
      p { text-transform: uppercase }
      p::before { content: "→" }
    </style>
    <div class="bg"></div>
    <div class="hidden"><img src="https://example.com/hidden.png">z</div>
    <img src="https://example.com/img.png">
    <p>ab</p>`;
    const fetch = fetchPng();

    await renderer.render(html, { width: 100, height: 100, images: { fetch } });

    expect(fetched(fetch)).toEqual(["https://example.com/bg.png", "https://example.com/img.png"]);
  });

  test("the images of an element tree the same way", async () => {
    const fetch = fetchPng();

    await renderer.render(
      {
        tagName: "div",
        style: "background-image: url(https://example.com/a.png)",
        children: "hi",
      },
      { width: 10, height: 10, images: { fetch } },
    );

    expect(fetched(fetch)).toEqual(["https://example.com/a.png"]);
  });

  test("the images of every scene of an animation, styled by every scene's <style>", async () => {
    const fetch = fetchPng();
    const animation = await renderer.renderAnimation({
      width: 10,
      height: 10,
      fps: 10,
      scenes: [
        {
          node: '<style>.b { width: 4px; height: 4px; background-image: url(https://example.com/b.png) }</style><div class="a"></div>',
          durationMs: 100,
        },
        { node: '<div class="b"></div><img src="https://example.com/c.png">', durationMs: 100 },
      ],
      images: { fetch },
    });

    expect(fetched(fetch)).toEqual(["https://example.com/b.png", "https://example.com/c.png"]);
    expect(animation.length).toBeGreaterThan(0);
  });

  test("the font subsets only a later scene uses", async () => {
    const subset = (key: string, range: [number, number]) => ({
      name: "Scene Subset",
      key: `scene-${key}`,
      unicodeRange: [range],
      data: mock(() => fontBytes),
    });
    const cyrillic = subset("cyrillic", [0x400, 0x4ff]);
    const greek = subset("greek", [0x370, 0x3ff]);

    await new Renderer().renderAnimation({
      width: 20,
      height: 20,
      fps: 10,
      scenes: [
        { node: "<p>a</p>", durationMs: 100 },
        { node: "<p>Ж</p>", durationMs: 100 },
      ],
      fonts: [cyrillic, greek],
    });

    expect(cyrillic.data).toHaveBeenCalledTimes(1);
    expect(greek.data).not.toHaveBeenCalled();
  });
});
