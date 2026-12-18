import { expect, mock, test } from "bun:test";
import { render, renderAnimation } from "../src";

const node = (
  <div style={{ width: 10, height: 10, backgroundColor: "rgb(0, 0, 255)" }}>
    <img src="https://example.com/missing.png" style={{ width: 10, height: 10 }} />
  </div>
);
const raw = { width: 10, height: 10, format: "raw" } as const;
const notFound = async () => new Response(null, { status: 404 });

test("an image that fails to fetch is left out", async () => {
  const image = await render(node, { ...raw, images: { fetch: notFound } });

  expect(Array.from(image.slice(0, 4))).toEqual([0, 0, 255, 255]);
});

test("an image allowUrl refuses rejects the render", async () => {
  await expect(
    render(node, { ...raw, images: { fetch: notFound, allowUrl: () => false } }),
  ).rejects.toThrow("URL blocked by allowUrl policy");
});

test("an image that fetches but does not decode is left out", async () => {
  const notAnImage = async () => new Response("<!doctype html><title>Not Found</title>");
  const image = await render(node, { ...raw, images: { fetch: notAnImage } });

  expect(Array.from(image.slice(0, 4))).toEqual([0, 0, 255, 255]);
});

test("fetches an image only a stylesheet names", async () => {
  const fetch = mock(async (_url: string | URL | Request) => new Response(null, { status: 404 }));

  await render(<div className="bg" />, {
    ...raw,
    css: ".bg { width: 10px; height: 10px; background-image: url(https://example.com/bg.png) }",
    images: { fetch },
  });

  expect(fetch.mock.calls.map(([url]) => String(url))).toEqual(["https://example.com/bg.png"]);
});

test("fetches what a scene draws under another HTML scene's <style>", async () => {
  const fetch = mock(async (_url: string | URL | Request) => new Response(null, { status: 404 }));

  await renderAnimation(
    [
      {
        node: "<style>.bg { width: 10px; height: 10px; background-image: url(https://example.com/bg.png) }</style><div></div>",
        durationMs: 100,
      },
      { node: '<div class="bg"></div>', durationMs: 100 },
    ],
    {
      width: 10,
      height: 10,
      fps: 10,
      images: { fetch },
      emoji: false,
    },
  );

  expect(fetch.mock.calls.map(([url]) => String(url))).toEqual(["https://example.com/bg.png"]);
});
