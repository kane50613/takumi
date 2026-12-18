import { mkdir, readFile, writeFile } from "node:fs/promises";
import { join } from "node:path";
import { render } from "takumi-js";
import { googleFonts, html } from "takumi-js/helpers";
import { applyLiquidGlass } from "./liquid-glass.ts";
import { applyLiquidGlassCpu } from "./liquid-glass-cpu.ts";

const width = 1200;
const height = 630;
const dpr = 2;
const pixelWidth = width * dpr;
const pixelHeight = height * dpr;
const glass = { x: 280, y: 320, width: 640, height: 240, radius: 48 };

const assets = join(import.meta.dirname, "../../../assets");
const fonts = await googleFonts({ families: ["Instrument Sans", "Noto Serif", "Noto Sans TC"] });
const images = [
  {
    src: "wallpaper",
    data: await readFile(join(assets, "images/benjamin-voros-phIFdC6lA4E-unsplash.jpg")),
  },
];

const scene = html`<img src="wallpaper" style="width: 100%; height: 100%; object-fit: cover" />`;

const raw = await render(scene, {
  width: pixelWidth,
  height: pixelHeight,
  format: "raw",
  devicePixelRatio: dpr,
  images,
});

const useCpu = process.argv.includes("--cpu");
const glassPx = {
  x: glass.x * dpr,
  y: glass.y * dpr,
  width: glass.width * dpr,
  height: glass.height * dpr,
  radius: glass.radius * dpr,
};
const thickness = 20 * dpr;

const start = performance.now();
const processed = useCpu
  ? applyLiquidGlassCpu(new Uint8Array(raw), pixelWidth, pixelHeight, glassPx, thickness)
  : await applyLiquidGlass(new Uint8Array(raw), pixelWidth, pixelHeight, glassPx, thickness);

console.log(`${useCpu ? "cpu" : "gpu"} filter: ${(performance.now() - start).toFixed(0)}ms`);

const progress = 0.42;

const label = "font-size: 15px; font-weight: 500; color: rgb(255 255 255 / 0.6)";

const composed = html`<div style="width: 100%; height: 100%; position: relative">
  <img
    src="glass"
    style="position: absolute; left: 0; top: 0; width: ${width}px; height: ${height}px"
  />
  <div
    style="position: absolute; left: ${glass.x}px; top: ${glass.y}px; width: ${glass.width}px; height: ${glass.height}px; display: flex; flex-direction: column; justify-content: space-between; padding: 36px"
  >
    <div style="display: flex; align-items: center; gap: 24px">
      <div
        style="width: 96px; height: 96px; border-radius: 24px; display: flex; align-items: center; justify-content: center; background-image: linear-gradient(160deg, #f2903d 0%, #c33764 100%); box-shadow: 0 4px 16px rgb(0 0 0 / 0.25)"
      >
        <div style="font-size: 48px; font-weight: 600; color: rgb(255 255 255 / 0.95)">匠</div>
      </div>
      <div style="display: flex; flex-direction: column; gap: 6px">
        <div style="font-family: Noto Serif; font-size: 42px; letter-spacing: 0.01em; color: white">
          Glasswork
        </div>
        <div style="font-size: 20px; font-weight: 500; color: rgb(255 255 255 / 0.72)">Takumi</div>
      </div>
    </div>
    <div style="display: flex; flex-direction: column; gap: 10px">
      <div
        style="width: 100%; height: 5px; border-radius: 3px; background-color: rgb(255 255 255 / 0.28); display: flex"
      >
        <div
          style="width: ${progress * 100}%; height: 100%; border-radius: 3px; background-color: rgb(255 255 255 / 0.92)"
        ></div>
      </div>
      <div style="display: flex; justify-content: space-between">
        <div style="${label}">1:07</div>
        <div style="${label}">-1:33</div>
      </div>
    </div>
  </div>
</div>`;

const webp = await render(composed, {
  width: pixelWidth,
  height: pixelHeight,
  format: "webp",
  quality: 90,
  devicePixelRatio: dpr,
  fonts,
  images: [{ src: "glass", data: { width: pixelWidth, height: pixelHeight, data: processed } }],
});

const outDir = join(import.meta.dirname, "../output");
const outFile = useCpu ? "liquid-glass-cpu.webp" : "liquid-glass.webp";

await mkdir(outDir, { recursive: true });
await writeFile(join(outDir, outFile), webp);
console.log(`wrote output/${outFile}`);
