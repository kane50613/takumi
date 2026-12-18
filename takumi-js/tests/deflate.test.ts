import { afterAll, describe, expect, test } from "bun:test";
import { inflateSync } from "node:zlib";
import { Renderer as NativeRenderer } from "@takumi-rs/core";
import { Renderer as WasmRenderer } from "@takumi-rs/wasm/node";

/** A frame of a PNG: its `fcTL` without the sequence number, if any, and its pixels as RGBA. */
type Frame = { control: number[] | undefined; rgba: Uint8Array };

type Chunk = { type: string; data: Uint8Array };

function chunksOf(png: Uint8Array): Chunk[] {
  const view = new DataView(png.buffer, png.byteOffset, png.byteLength);
  const chunks: Chunk[] = [];

  for (let at = 8; at < png.length;) {
    const length = view.getUint32(at);

    chunks.push({
      type: new TextDecoder().decode(png.subarray(at + 4, at + 8)),
      data: png.subarray(at + 8, at + 8 + length),
    });
    at += 12 + length;
  }

  return chunks;
}

function uint32(data: Uint8Array, at: number): number {
  return new DataView(data.buffer, data.byteOffset, data.byteLength).getUint32(at);
}

function paeth(left: number, up: number, upperLeft: number): number {
  const estimate = left + up - upperLeft;
  const toLeft = Math.abs(estimate - left);
  const toUp = Math.abs(estimate - up);
  const toUpperLeft = Math.abs(estimate - upperLeft);

  if (toLeft <= toUp && toLeft <= toUpperLeft) {
    return left;
  }

  return toUp <= toUpperLeft ? up : upperLeft;
}

/** The samples `scanlines` hold once each row's filter is undone. */
function unfilter(scanlines: Uint8Array, width: number, height: number, bpp: number): Uint8Array {
  const stride = width * bpp;
  const out = new Uint8Array(stride * height);

  for (let y = 0; y < height; y++) {
    const filter = scanlines[y * (stride + 1)];

    for (let x = 0; x < stride; x++) {
      const at = y * stride + x;
      const raw = scanlines[y * (stride + 1) + 1 + x] ?? 0;
      const left = x >= bpp ? (out[at - bpp] ?? 0) : 0;
      const up = y > 0 ? (out[at - stride] ?? 0) : 0;
      const upperLeft = x >= bpp && y > 0 ? (out[at - stride - bpp] ?? 0) : 0;
      const predicted = [0, left, up, (left + up) >> 1, paeth(left, up, upperLeft)][filter ?? 0];

      if (predicted === undefined) {
        throw new RangeError(`Row ${y} has filter type ${filter}`);
      }

      out[at] = (raw + predicted) & 0xff;
    }
  }

  return out;
}

/** Every frame of `png`, its pixels expanded to RGBA. */
function decodePng(png: Uint8Array): Frame[] {
  const chunks = chunksOf(png);
  const header = chunks.find(({ type }) => type === "IHDR")?.data;

  if (!header) {
    throw new TypeError("The PNG has no IHDR");
  }

  const colorType = header[9];
  const bpp = { 2: 3, 3: 1, 6: 4 }[colorType ?? 0];
  const palette = chunks.find(({ type }) => type === "PLTE")?.data;
  const alphas = chunks.find(({ type }) => type === "tRNS")?.data;
  const parts: { control: Uint8Array | undefined; data: Uint8Array[] }[] = [];

  if (bpp === undefined || header[8] !== 8) {
    throw new TypeError(`Color type ${colorType} is not one takumi writes`);
  }

  for (const { type, data } of chunks) {
    if (type === "fcTL") {
      parts.push({ control: data.subarray(4), data: [] });
    } else if (type === "IDAT" || type === "fdAT") {
      const last = parts.at(-1) ?? { control: undefined, data: [] };

      if (parts.length === 0) {
        parts.push(last);
      }

      last.data.push(type === "fdAT" ? data.subarray(4) : data);
    }
  }

  return parts.map(({ control, data }) => {
    const sized = control ?? header;
    const width = uint32(sized, 0);
    const height = uint32(sized, 4);
    const samples = unfilter(new Uint8Array(inflateSync(Buffer.concat(data))), width, height, bpp);
    const rgba = new Uint8Array(width * height * 4);

    for (let pixel = 0; pixel < width * height; pixel++) {
      if (bpp === 1) {
        const index = samples[pixel] ?? 0;

        rgba.set(palette?.subarray(index * 3, index * 3 + 3) ?? [], pixel * 4);
        rgba[pixel * 4 + 3] = alphas?.[index] ?? 255;
      } else {
        rgba.set(samples.subarray(pixel * bpp, pixel * bpp + 3), pixel * 4);
        rgba[pixel * 4 + 3] = bpp === 4 ? (samples[pixel * bpp + 3] ?? 0) : 255;
      }
    }

    return { control: control && Array.from(control), rgba };
  });
}

/** A noisy photograph-like `width` by `height` RGBA image, with alpha when `alpha`. */
function photo(width: number, height: number, alpha: boolean): Uint8Array {
  const pixels = new Uint8Array(width * height * 4);

  for (let y = 0; y < height; y++) {
    for (let x = 0; x < width; x++) {
      const noise = (Math.imul(x, 2654435761) ^ Math.imul(y, 40503)) & 0xff;

      pixels.set(
        [(x * 3 + noise / 8) & 0xff, (y * 5 + noise / 4) & 0xff, noise, alpha ? 255 - x : 255],
        (y * width + x) * 4,
      );
    }
  }

  return pixels;
}

const images = [
  { src: "photo", data: { width: 48, height: 32, data: photo(48, 32, false) } },
  { src: "translucent", data: { width: 40, height: 24, data: photo(40, 24, true) } },
];

const gradient = `<div style="width: 100%; height: 100%; display: flex; align-items: center; justify-content: center; background-image: linear-gradient(135deg, #0f172a, #db2777 60%, #fbbf24); color: white; font-size: 32px"><div style="padding: 16px; border-radius: 24px; box-shadow: 0 8px 24px rgba(0, 0, 0, 0.5)">Deflated by the host</div></div>`;
const flat = `<div style="width: 100%; height: 100%; display: flex; gap: 8px; padding: 8px"><div style="flex: 1; background-color: rgb(255, 0, 0)"></div><div style="flex: 1; background-color: rgba(0, 0, 255, 0.5)"></div></div>`;
const translucent = `<div style="width: 100%; height: 100%; background-image: radial-gradient(circle, rgba(16, 185, 129, 0.9), transparent 70%)"></div>`;
const withImages = `<div style="width: 100%; height: 100%; display: flex; gap: 4px; background-color: #eee"><img src="photo" style="width: 96px; height: 64px"><img src="translucent" style="width: 40px; height: 24px"></div>`;

/** Each document with the PNG color type it writes: RGB, palette indices with alpha, or RGBA. */
const documents = [
  { name: "gradient", html: gradient, colorType: 2 },
  { name: "flat", html: flat, colorType: 3 },
  { name: "translucent", html: translucent, colorType: 6 },
  { name: "images", html: withImages, colorType: 2 },
];

const native = new NativeRenderer();
const wasm = new WasmRenderer();
const size = { width: 160, height: 96, images };

afterAll(() => {
  wasm.free();
});

/** What the native and the WebAssembly build render `html` as in `format`. */
async function both(html: string, format: "png" | "ico", width = size.width) {
  const options = { ...size, width, height: format === "ico" ? width : size.height, format };

  return Promise.all([native.render(html, options), wasm.render(html, options)]);
}

/** The `IHDR` of `png`. */
function headerOf(png: Uint8Array): Uint8Array | undefined {
  return chunksOf(png).find(({ type }) => type === "IHDR")?.data;
}

describe("PNG data the host deflates decodes to the native pixels", () => {
  for (const { name, html, colorType } of documents) {
    test(`png: ${name}`, async () => {
      const [fromNative, fromWasm] = await both(html, "png");

      expect(headerOf(fromWasm)?.[9]).toBe(colorType);
      expect(headerOf(fromWasm)).toEqual(headerOf(fromNative));
      expect(fromWasm).not.toEqual(fromNative);
      expect(decodePng(fromWasm)).toEqual(decodePng(fromNative));
    });
  }

  test("ico", async () => {
    const [fromNative, fromWasm] = await both(gradient, "ico", 64);
    const pngLength = new DataView(fromWasm.buffer, fromWasm.byteOffset).getUint32(14, true);

    expect(fromWasm.subarray(0, 8)).toEqual(fromNative.subarray(0, 8));
    expect(pngLength).toBe(fromWasm.length - 22);
    expect(decodePng(fromWasm.subarray(22))).toEqual(decodePng(fromNative.subarray(22)));
  });

  test("apng", async () => {
    const scenes = ["#0ea5e9", "#f43f5e", "#f43f5e", "#84cc16"].map((color, index) => ({
      node: `<div style="width: 100%; height: 100%; background-color: white"><div style="width: 40px; height: 40px; margin-left: ${index * 24}px; background-image: linear-gradient(${color}, transparent)"></div></div>`,
      duration: 100,
    }));
    const options = { width: 120, height: 60, fps: 10, format: "apng", scenes } as const;
    const [fromNative, fromWasm] = await Promise.all([
      native.renderAnimation(options),
      wasm.renderAnimation(options),
    ]);
    const frames = decodePng(fromWasm);

    expect(frames).toHaveLength(4);
    expect(frames).toEqual(decodePng(fromNative));
  });

  test("svg", async () => {
    const [fromNative, fromWasm] = await Promise.all([
      native.renderSvg(withImages, size),
      wasm.renderSvg(withImages, size),
    ]);
    const embedded = /data:image\/png;base64,([A-Za-z0-9+/=]+)/g;
    const pngs = (svg: string) =>
      Array.from(svg.matchAll(embedded), ([, data]) =>
        decodePng(Buffer.from(data ?? "", "base64")),
      );

    expect(pngs(fromWasm)).toHaveLength(2);
    expect(pngs(fromWasm)).toEqual(pngs(fromNative));
    expect(fromWasm.replaceAll(embedded, "")).toBe(fromNative.replaceAll(embedded, ""));
  });
});
