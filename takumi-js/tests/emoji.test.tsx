import { expect, mock, test } from "bun:test";
import { render } from "../src";

const twemoji = "https://cdn.jsdelivr.net/gh/jdecked/twemoji@17.0.2/assets/svg/1f600.svg";
const red =
  '<svg xmlns="http://www.w3.org/2000/svg" width="1" height="1"><rect width="1" height="1" fill="red"/></svg>';
const raw = { width: 20, height: 20, format: "raw" } as const;

function stubFetch() {
  return mock(
    async (_url: string | URL | Request) =>
      new Response(red, { headers: { "content-type": "image/svg+xml" } }),
  );
}

/** The RGBA of the pixel at the center of a raw 20 by 20 render. */
function center(image: Uint8Array): number[] {
  const offset = (10 * 20 + 10) * 4;

  return Array.from(image.slice(offset, offset + 4));
}

test("draws the emoji in an HTML string as an image from the CDN", async () => {
  const fetch = stubFetch();
  const image = await render('<div style="font-size: 20px">😀</div>', {
    ...raw,
    images: { fetch },
  });

  expect(fetch.mock.calls.map(([url]) => String(url))).toEqual([twemoji]);
  expect(center(image)).toEqual([255, 0, 0, 255]);
});

test("draws the emoji in JSX as an image from the CDN", async () => {
  const fetch = stubFetch();
  const image = await render(<div style={{ fontSize: 20 }}>😀</div>, {
    ...raw,
    images: { fetch },
  });

  expect(fetch.mock.calls.map(([url]) => String(url))).toEqual([twemoji]);
  expect(center(image)).toEqual([255, 0, 0, 255]);
});

test("leaves an emoji whose image fails to fetch to the fonts", async () => {
  const fetch = mock(async (_url: string | URL | Request) => new Response(null, { status: 404 }));
  const image = await render(<div style={{ fontSize: 20 }}>😀</div>, { ...raw, images: { fetch } });

  expect(fetch.mock.calls.map(([url]) => String(url))).toEqual([twemoji]);
  expect(center(image)).not.toEqual([255, 0, 0, 255]);
});

test("draws a cluster as the image a loadGlyphImages hook returns, in place of emoji", async () => {
  const fetch = stubFetch();
  const image = await render(<div style={{ fontSize: 20 }}>😀</div>, {
    ...raw,
    images: { fetch },
    loadGlyphImages: (clusters) =>
      clusters.includes("😀") ? { "😀": "https://example.com/smile.svg" } : undefined,
  });

  expect(fetch.mock.calls.map(([url]) => String(url))).toEqual(["https://example.com/smile.svg"]);
  expect(center(image)).toEqual([255, 0, 0, 255]);
});

test("draws a ZWJ sequence as one image, keeping it text", async () => {
  const fetch = stubFetch();

  await render(<div style={{ fontSize: 20 }}>👨‍👩‍👧</div>, { ...raw, images: { fetch } });

  expect(fetch.mock.calls.map(([url]) => String(url))).toEqual([
    "https://cdn.jsdelivr.net/gh/jdecked/twemoji@17.0.2/assets/svg/1f468-200d-1f469-200d-1f467.svg",
  ]);
});

test("leaves an emoji a loaded font draws to the font", async () => {
  const fetch = stubFetch();
  const twemojiFont = await Bun.file(
    "../assets/fonts/twemoji/TwemojiMozilla-colr.woff2",
  ).arrayBuffer();

  await render(<div style={{ fontSize: 20 }}>😀</div>, {
    ...raw,
    images: { fetch },
    fonts: [{ name: "Twemoji Mozilla", data: twemojiFont }],
  });

  expect(fetch).not.toHaveBeenCalled();
});

test("hands loadFallbackFonts an emoji whose image fails to fetch", async () => {
  const fetch = mock(async (_url: string | URL | Request) => new Response(null, { status: 404 }));
  const loadFallbackFonts = mock((_characters: string[]) => undefined);

  await render(<div style={{ fontSize: 20 }}>😀</div>, {
    ...raw,
    images: { fetch },
    loadFallbackFonts,
  });

  expect(loadFallbackFonts.mock.calls).toEqual([[["😀"]]]);
});

test("falls back to the fonts past a glyph image of its own that fails to fetch", async () => {
  const fetch = mock(async (_url: string | URL | Request) => new Response(null, { status: 404 }));
  const loadFallbackFonts = mock((_characters: string[]) => undefined);

  await render(<div style={{ fontSize: 20 }}>中</div>, {
    ...raw,
    emoji: "from-font",
    images: { fetch },
    glyphImages: { 中: "https://images.test/zhong.png" },
    loadFallbackFonts,
  });

  expect(fetch.mock.calls.map(([url]) => String(url))).toEqual(["https://images.test/zhong.png"]);
  expect(loadFallbackFonts.mock.calls).toEqual([[["中"]]]);
});

test("loads the @font-face file an emoji's SVG uses, moving past one that fails", async () => {
  const svg =
    '<svg xmlns="http://www.w3.org/2000/svg" width="1" height="1"><style>@font-face { font-family: Glyph; src: url(https://fonts.test/glyph.woff2), url(https://fonts.test/backup.woff2) }</style><text font-family="Glyph">a</text></svg>';
  const fetch = mock(async (url: string | URL | Request) =>
    String(url).endsWith(".svg")
      ? new Response(svg, { headers: { "content-type": "image/svg+xml" } })
      : new Response(null, { status: 404 }),
  );

  await render(<div style={{ fontSize: 20 }}>😀</div>, {
    ...raw,
    images: { fetch },
    loadGlyphImages: () => ({ "😀": "https://images.test/smile.svg" }),
  });

  expect(fetch.mock.calls.map(([url]) => String(url))).toEqual(
    expect.arrayContaining(["https://fonts.test/glyph.woff2", "https://fonts.test/backup.woff2"]),
  );
});
