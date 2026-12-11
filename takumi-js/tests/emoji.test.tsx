import { expect, mock, spyOn, test } from "bun:test";
import { type Fallback, render } from "../src";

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

test("fetches no emoji image with emoji: false", async () => {
  const fetch = stubFetch();

  await render(<div style={{ fontSize: 20 }}>😀</div>, { ...raw, emoji: false, images: { fetch } });

  expect(fetch).not.toHaveBeenCalled();
});

test('treats the deprecated emoji: "from-font" as false, warning once', async () => {
  const fetch = stubFetch();
  const warn = spyOn(console, "warn").mockImplementation(() => {});
  const options = { ...raw, emoji: "from-font", images: { fetch } } as const;

  await render(<div style={{ fontSize: 20 }}>😀</div>, options);
  await render(<div style={{ fontSize: 20 }}>😀</div>, options);

  const deprecations = warn.mock.calls.filter(([message]) =>
    String(message).includes("deprecated"),
  );

  warn.mockRestore();

  expect(fetch).not.toHaveBeenCalled();
  expect(deprecations).toEqual([
    ['takumi: `emoji: "from-font"` is deprecated, use `emoji: false` instead.'],
  ]);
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

test("hands loadFallbacks each grapheme no font draws, by presentation", async () => {
  const loadFallbacks = mock((_fallbacks: Fallback[]) => undefined);

  await render(<div style={{ fontSize: 20 }}>😀中</div>, { ...raw, loadFallbacks });

  expect(loadFallbacks.mock.calls).toEqual([
    [
      [
        { type: "emoji", grapheme: "😀" },
        { type: "text", grapheme: "中" },
      ],
    ],
  ]);
});

test("draws an emoji as the image loadFallbacks returns, in place of emoji", async () => {
  const fetch = stubFetch();
  const image = await render(<div style={{ fontSize: 20 }}>😀</div>, {
    ...raw,
    images: { fetch },
    loadFallbacks: (fallbacks) =>
      fallbacks.map(({ grapheme }) => ({
        type: "image",
        grapheme,
        src: "https://example.com/smile.svg",
      })),
  });

  expect(fetch.mock.calls.map(([url]) => String(url))).toEqual(["https://example.com/smile.svg"]);
  expect(center(image)).toEqual([255, 0, 0, 255]);
});

test("loads the font loadFallbacks returns with the render", async () => {
  const fetch = stubFetch();
  const twemojiFont = await Bun.file(
    "../assets/fonts/twemoji/TwemojiMozilla-colr.woff2",
  ).arrayBuffer();
  const image = await render(<div style={{ fontSize: 20 }}>😀</div>, {
    ...raw,
    images: { fetch },
    loadFallbacks: () => [{ type: "font", font: { name: "Twemoji Mozilla", data: twemojiFont } }],
  });

  const withoutFont = await render(<div style={{ fontSize: 20 }}>😀</div>, {
    ...raw,
    emoji: false,
  });

  expect(fetch).not.toHaveBeenCalled();
  expect(Buffer.from(image).equals(Buffer.from(withoutFont))).toBe(false);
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

test("leaves a grapheme image of its own that fails to fetch to the fonts, without rejecting", async () => {
  const fetch = mock(async (_url: string | URL | Request) => new Response(null, { status: 404 }));

  await render(<div style={{ fontSize: 20 }}>中</div>, {
    ...raw,
    emoji: false,
    images: { fetch },
    graphemeImages: { 中: "https://images.test/zhong.png" },
  });

  expect(fetch.mock.calls.map(([url]) => String(url))).toEqual(["https://images.test/zhong.png"]);
});
