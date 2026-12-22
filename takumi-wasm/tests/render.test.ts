import { afterAll, describe, expect, test } from "bun:test";
import { readFile } from "node:fs/promises";
import { join } from "node:path";
import { Renderer } from "../bundlers/node";

const assetsRoot = join(import.meta.dir, "../../assets");
const fontsRoot = join(assetsRoot, "fonts");
const imagesRoot = join(assetsRoot, "images");
const fontFiles = [
  "manrope/manrope-latin-wght-normal.woff2",
  "plus-jakarta-sans/PlusJakartaSans-VariableFont_wght.woff2",
  "archivo/Archivo-VariableFont_wdth,wght.ttf",
  "twemoji/TwemojiMozilla-colr.woff2",
] as const;
const fonts = await Promise.all(
  fontFiles.map(async (file) => await readFile(join(fontsRoot, file))),
);
const renderer = new Renderer();
const rendererWithoutDefaultFonts = new Renderer();

afterAll(() => {
  renderer.free();
  rendererWithoutDefaultFonts.free();
});

const localImagePath = join(imagesRoot, "yeecord.png");
const manropeFont = await readFile(join(fontsRoot, fontFiles[0]));

const localImage = await readFile(localImagePath);
const dataUri = `data:image/png;base64,${Buffer.from(localImage).toString("base64")}`;

const node = {
  tagName: "div",
  style:
    "display: flex; justify-content: center; align-items: center; gap: 1.5rem; font-size: 1.5rem; background-color: white; width: 100%; height: 100%",
  children: [
    {
      tagName: "img",
      attributes: { src: dataUri, width: 96, height: 96 },
      style: "border-radius: 25%",
    },
    "Data URI",
  ],
};

describe("setup", () => {
  test(`registerFont (${fonts.length})`, async () => {
    expect(await Promise.all(fonts.map((font) => renderer.registerFont(font)))).toHaveLength(
      fonts.length,
    );
  });

  test("registerFont without default fonts", async () => {
    await rendererWithoutDefaultFonts.registerFont({
      name: "Manrope",
      data: manropeFont,
      weight: 400,
      style: "normal",
    });
  });
});

describe("render", () => {
  test.each([
    {
      file: "segmented.png",
      html: '<div style="width:100%;height:100%;background:#14364b;padding:64px 128px"><div style="width:100%;height:100%;background:#ff9f75"></div></div>',
      size: { width: 1024, height: 640 },
    },
    {
      file: "flat-card.png",
      html: '<div style="width:100%;height:100%;background:#183646;color:white;padding:16px;font:36px sans-serif">Takumi<div style="font-size:20px;color:#ff9f75">Image rendering</div></div>',
      size: { width: 256, height: 128 },
    },
  ])("round-trips every pixel of $file", async ({ file, html, size }) => {
    using local = new Renderer();
    const expected = await local.render(html, { ...size, format: "raw" });
    const png = await local.render(html, { ...size, format: "png" });
    const golden = await readFile(join(import.meta.dir, "fixtures", file));

    for (const data of [golden, png]) {
      const pixels = await local.render(
        `<img src="tile.png" width="${size.width}" height="${size.height}">`,
        {
          ...size,
          format: "raw",
          images: [{ src: "tile.png", data, cache: "none" }],
        },
      );

      expect(pixels).toEqual(expected);
    }
  });

  test("webp", async () => {
    const result = await renderer.render(node, {
      width: 1200,
      height: 630,
      format: "webp",
    });

    expect(result).toBeInstanceOf(Uint8Array);
  });

  test.each(["still", "animated"])("reads %s lossless WebP pixels back as RGBA", async (kind) => {
    const tile = (color: string) => ({
      tagName: "div",
      style: `width: 2px; height: 2px; background: ${color}`,
    });
    const scenes = ["red", "blue"].map((color) => ({ node: tile(color), duration: 100 }));
    const size = { width: 2, height: 2 };
    const data =
      kind === "still"
        ? await renderer.render(tile("red"), { ...size, format: "webp" })
        : await renderer.renderAnimation({ ...size, format: "webp", fps: 10, scenes });
    const images = [{ src: "tile.webp", data }];
    const red = [255, 0, 0, 255];
    const colors = kind === "still" ? [red] : [red, [0, 0, 255, 255]];

    for (const [index, color] of colors.entries()) {
      const pixels = await renderer.render('<img src="tile.webp" width="2" height="2">', {
        ...size,
        format: "raw",
        images,
        time: index * 100,
      });

      expect([...pixels]).toEqual([...color, ...color, ...color, ...color]);
    }
  });

  test("png", async () => {
    const result = await renderer.render(node, {
      width: 1200,
      height: 630,
      format: "png",
    });

    expect(result).toBeInstanceOf(Uint8Array);
  });

  test("jpeg 75%", async () => {
    const result = await renderer.render(node, {
      width: 1200,
      height: 630,
      format: "jpeg",
      quality: 75,
    });

    expect(result).toBeInstanceOf(Uint8Array);
  });

  test("jpeg 100%", async () => {
    const result = await renderer.render(node, {
      width: 1200,
      height: 630,
      format: "jpeg",
      quality: 100,
    });

    expect(result).toBeInstanceOf(Uint8Array);
  });

  test("ico", async () => {
    const result = await renderer.render(node, {
      width: 256,
      height: 256,
      format: "ico",
    });

    expect(result).toBeInstanceOf(Uint8Array);
    expect(Buffer.from(result.subarray(0, 4))).toEqual(Buffer.from([0, 0, 1, 0]));
  });

  test("raw RGBA image source", async () => {
    const data = new Uint8Array(8 * 8 * 4);
    for (let i = 0; i < data.length; i += 4) {
      data[i] = 255;
      data[i + 3] = 128;
    }

    const result = await renderer.render(
      {
        tagName: "div",
        style: "display: flex; width: 100%; height: 100%; background-color: black",
        children: { tagName: "img", attributes: { src: { width: 8, height: 8, data } } },
      },
      { width: 8, height: 8, format: "raw" },
    );

    // 50% red premultiplied over black.
    expect(Math.abs((result[0] ?? 0) - 128)).toBeLessThanOrEqual(2);
    expect(result[1]).toBe(0);
    expect(result[3]).toBe(255);
  });

  test("raw RGBA image source with premultiplied bytes", async () => {
    const data = new Uint8Array(8 * 8 * 4);
    for (let i = 0; i < data.length; i += 4) {
      data[i] = 128;
      data[i + 3] = 128;
    }

    const result = await renderer.render(
      {
        tagName: "div",
        style: "display: flex; width: 100%; height: 100%; background-color: black",
        children: {
          tagName: "img",
          attributes: { src: { width: 8, height: 8, data, premultiplied: true } },
        },
      },
      { width: 8, height: 8, format: "raw" },
    );

    expect(Math.abs((result[0] ?? 0) - 128)).toBeLessThanOrEqual(2);
    expect(result[3]).toBe(255);
  });

  test("raw RGBA image source rejects mismatched length", async () => {
    await expect(
      renderer.render(
        {
          tagName: "div",
          children: {
            tagName: "img",
            attributes: { src: { width: 8, height: 8, data: new Uint8Array(4) } },
          },
        },
        {
          width: 8,
          height: 8,
        },
      ),
    ).rejects.toThrow();
  });

  test("auto-calculated dimensions", async () => {
    const result = await renderer.render(node, {
      format: "png",
    });

    expect(result).toBeInstanceOf(Uint8Array);
  });

  test("with debug borders", async () => {
    const result = await renderer.render(node, {
      width: 1200,
      height: 630,
      format: "png",
      drawDebugBorder: true,
    });

    expect(result).toBeInstanceOf(Uint8Array);
  });

  test("with device pixel ratio 2.0", async () => {
    const result = await renderer.render(node, {
      width: 1200,
      height: 630,
      format: "png",
      devicePixelRatio: 2.0,
    });

    expect(result).toBeInstanceOf(Uint8Array);
  });

  test("with fetched resources", async () => {
    const result = await renderer.render(node, {
      width: 1200,
      height: 630,
      format: "png",
      images: [
        {
          src: "../assets/images/yeecord.png",
          data: new Uint8Array(localImage),
        },
      ],
    });

    expect(result).toBeInstanceOf(Uint8Array);
  });

  test("with no options provided", async () => {
    const result = await renderer.render(node);

    expect(result).toBeInstanceOf(Uint8Array);
  });

  test("with default fonts disabled", async () => {
    const result = await rendererWithoutDefaultFonts.render(
      { tagName: "div", style: "font-family: Manrope; font-size: 2rem", children: "Manrope" },
      {
        width: 400,
        height: 120,
        format: "png",
      },
    );

    expect(result).toBeInstanceOf(Uint8Array);
  });
});

describe("renderAsDataUrl", () => {
  test("with time applied to stylesheet animation", async () => {
    const animated = await renderer.measure(
      { tagName: "div" },
      {
        width: 200,
        height: 100,
        time: 500,
        css: [
          `
            div {
              width: 100px;
              animation-name: grow;
              animation-duration: 1000ms;
              animation-timing-function: linear;
              animation-fill-mode: both;
            }

            @keyframes grow {
              from { width: 100px; }
              to { width: 200px; }
            }
          `,
        ],
      },
    );

    expect(animated.width).toBe(150);
  });

  test("default format (png)", async () => {
    const result = await renderer.renderAsDataUrl(node, { width: 1200, height: 630 });

    expect(result).toMatch(/^data:image\/png;base64,/);
    expect(result.length).toBeGreaterThan(100);
  });

  test("webp format", async () => {
    const result = await renderer.renderAsDataUrl(node, {
      width: 1200,
      height: 630,
      format: "webp",
    });

    expect(result).toMatch(/^data:image\/webp;base64,/);
    expect(result.length).toBeGreaterThan(100);
  });

  test("jpeg format with quality", async () => {
    const result = await renderer.renderAsDataUrl(node, {
      width: 1200,
      height: 630,
      format: "jpeg",
      quality: 75,
    });

    expect(result).toMatch(/^data:image\/jpeg;base64,/);
    expect(result.length).toBeGreaterThan(100);
  });

  test("ico format", async () => {
    const result = await renderer.renderAsDataUrl(node, {
      width: 256,
      height: 256,
      format: "ico",
    });

    expect(result).toMatch(/^data:image\/x-icon;base64,/);
    expect(result.length).toBeGreaterThan(100);
  });

  describe("renderAnimation", () => {
    const scene = {
      node,
      duration: 1000,
    };

    test("webp", async () => {
      const result = await renderer.renderAnimation({
        scenes: [scene],
        width: 1200,
        height: 630,
        format: "webp",
        fps: 1,
      });

      expect(result).toBeInstanceOf(Uint8Array);
    });

    test("apng", async () => {
      const result = await renderer.renderAnimation({
        scenes: [scene],
        width: 1200,
        height: 630,
        format: "apng",
        fps: 1,
      });

      expect(result).toBeInstanceOf(Uint8Array);
    });

    test("gif", async () => {
      const result = await renderer.renderAnimation({
        scenes: [scene],
        width: 1200,
        height: 630,
        format: "gif",
        fps: 1,
      });

      expect(result).toBeInstanceOf(Uint8Array);
      expect(Buffer.from(result.subarray(0, 6)).toString("ascii")).toMatch(/^GIF8[79]a$/);
    });

    test("applies structured keyframes over the timeline", async () => {
      const base = "width: 128px; height: 128px; background-color: #ef4444";
      const staticNode = { tagName: "div", style: base };
      const animatedNode = {
        tagName: "div",
        style: `${base}; animation-name: grow; animation-duration: 1000ms; animation-iteration-count: infinite`,
      };
      const grow = {
        keyframes: "grow",
        steps: [
          { offset: "0%", style: { borderRadius: "0px" } },
          { offset: "100%", style: { borderRadius: "64px" } },
        ],
      };

      const staticOut = await renderer.renderAnimation({
        scenes: [{ node: staticNode, duration: 1000 }],
        width: 128,
        height: 128,
        format: "webp",
        fps: 12,
      });
      const animatedOut = await renderer.renderAnimation({
        scenes: [{ node: animatedNode, duration: 1000 }],
        width: 128,
        height: 128,
        format: "webp",
        fps: 12,
        css: [grow],
      });

      // The static timeline dedups to one frame; the animated one keeps distinct
      // frames, so its output is much larger.
      expect(animatedOut.length).toBeGreaterThan(staticOut.length * 2);
    });
  });

  test("with a keyframes rule in css", async () => {
    const animated = await renderer.measure(
      { tagName: "div" },
      {
        width: 200,
        height: 100,
        time: 500,
        css: [
          `
            div {
              width: 100px;
              animation-name: grow;
              animation-duration: 1000ms;
              animation-timing-function: linear;
              animation-fill-mode: both;
            }
          `,
          {
            keyframes: "grow",
            steps: [
              { offset: "from", style: { width: "100px" } },
              { offset: "to", style: { width: "200px" } },
            ],
          },
        ],
      },
    );

    expect(animated.width).toBe(150);
  });
});

test("a using block frees the renderer", () => {
  const local = new Renderer();

  {
    using _disposed = local;
  }

  expect(() => local.clearFonts()).toThrow();
});
