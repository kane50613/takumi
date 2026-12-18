// The documents the host-deflate test renders on the native binding and, in a process of its own,
// on the WebAssembly one.

type ImageEntry = { src: string; data: { width: number; height: number; data: Uint8Array } };

type Document = { name: string; html: string; colorType: number };

type Size = { width: number; height: number; images: ImageEntry[] };

type Scene = { node: string; duration: number };

type Animation = { width: number; height: number; fps: number; format: "apng"; scenes: Scene[] };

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

export const images: ImageEntry[] = [
  { src: "photo", data: { width: 48, height: 32, data: photo(48, 32, false) } },
  { src: "translucent", data: { width: 40, height: 24, data: photo(40, 24, true) } },
];

export const gradient: string = `<div style="width: 100%; height: 100%; display: flex; align-items: center; justify-content: center; background-image: linear-gradient(135deg, #0f172a, #db2777 60%, #fbbf24); color: white; font-size: 32px"><div style="padding: 16px; border-radius: 24px; box-shadow: 0 8px 24px rgba(0, 0, 0, 0.5)">Deflated by the host</div></div>`;
const flat = `<div style="width: 100%; height: 100%; display: flex; gap: 8px; padding: 8px"><div style="flex: 1; background-color: rgb(255, 0, 0)"></div><div style="flex: 1; background-color: rgba(0, 0, 255, 0.5)"></div></div>`;
const translucent = `<div style="width: 100%; height: 100%; background-image: radial-gradient(circle, rgba(16, 185, 129, 0.9), transparent 70%)"></div>`;
export const withImages: string = `<div style="width: 100%; height: 100%; display: flex; gap: 4px; background-color: #eee"><img src="photo" style="width: 96px; height: 64px"><img src="translucent" style="width: 40px; height: 24px"></div>`;

/** Each document with the PNG color type it writes: RGB, palette indices with alpha, or RGBA. */
export const documents: Document[] = [
  { name: "gradient", html: gradient, colorType: 2 },
  { name: "flat", html: flat, colorType: 3 },
  { name: "translucent", html: translucent, colorType: 6 },
  { name: "images", html: withImages, colorType: 2 },
];

export const size: Size = { width: 160, height: 96, images };

const scenes: Scene[] = ["#0ea5e9", "#f43f5e", "#f43f5e", "#84cc16"].map((color, index) => ({
  node: `<div style="width: 100%; height: 100%; background-color: white"><div style="width: 40px; height: 40px; margin-left: ${index * 24}px; background-image: linear-gradient(${color}, transparent)"></div></div>`,
  duration: 100,
}));

export const animation: Animation = { width: 120, height: 60, fps: 10, format: "apng", scenes };

/** The options a render of `format` takes, `width` wide and square for ICO. */
export function optionsOf(
  format: "png" | "ico",
  width: number = size.width,
): Size & { format: "png" | "ico" } {
  return { ...size, width, height: format === "ico" ? width : size.height, format };
}
