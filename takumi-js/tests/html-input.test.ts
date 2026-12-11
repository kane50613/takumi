import { expect, mock, spyOn, test } from "bun:test";
import { Renderer } from "@takumi-rs/core";
import { render, renderAnimation } from "../src";

const raw = { width: 10, height: 10, format: "raw" } as const;

test.each(["twemoji", false] as const)(
  "hands HTML to the renderer as written with %s emoji",
  async (emoji) => {
    const renderer = new Renderer();
    const call = spyOn(renderer, "prepare");
    const html = "<div>a</div>";

    await render(html, { ...raw, renderer, emoji });

    expect(call.mock.calls[0]?.[0]).toBe(html);
  },
);

test("fetches the emoji and stylesheet images HTML draws", async () => {
  const fetch = mock(async (_url: string | URL | Request) => new Response(null, { status: 404 }));

  await render(
    '<style>.bg { background-image: url(https://example.com/bg.png) }</style><div class="bg">Hi 😀</div>',
    { ...raw, images: { fetch, throwOnError: false } },
  );

  expect(fetch.mock.calls.map(([url]) => String(url)).sort()).toEqual([
    "https://cdn.jsdelivr.net/gh/jdecked/twemoji@17.0.2/assets/svg/1f600.svg",
    "https://example.com/bg.png",
  ]);
});

test.each(["twemoji", false] as const)(
  "hands an HTML scene to the renderer as written with %s emoji",
  async (emoji) => {
    const renderer = new Renderer();
    const call = spyOn(renderer, "prepareAnimation");
    const html = "<style>p { color: red }</style><p>a</p>";

    await renderAnimation({
      renderer,
      width: 10,
      height: 10,
      fps: 1,
      format: "gif",
      emoji,
      scenes: [{ node: html, durationMs: 1000 }],
    });

    expect(call.mock.calls[0]?.[0].scenes[0]?.node).toBe(html);
  },
);

test("hands Hono's markup to the renderer as the HTML Hono renders", async () => {
  const renderer = new Renderer();
  const call = spyOn(renderer, "prepare");
  const html = "<p>HELLO<!-- --> WORLD</p>";

  await render(Object.assign(new String(html), { isEscaped: true }), { ...raw, renderer });

  expect(call.mock.calls[0]?.[0]).toBe(html);
});
