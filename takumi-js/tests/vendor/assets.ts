import { readFileSync } from "node:fs";

const assets = import.meta.dir + "/../../../assets";
export const font: Buffer<ArrayBuffer> = readFileSync(
  assets + "/fonts/geist/geist-latin-wght-300-800.ttf",
);
export const image: Buffer<ArrayBuffer> = readFileSync(assets + "/images/orientation/6.png");
export function asset(path: string): Buffer<ArrayBuffer> {
  return /\.(woff2?|ttf|otf)\b/i.test(path) ? font : image;
}

Object.assign(globalThis, {
  fetch: async (url: string | Request) =>
    new Response(asset(url instanceof Request ? url.url : String(url))),
});
