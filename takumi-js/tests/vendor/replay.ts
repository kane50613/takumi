import { font, image } from "./assets";
import type { FontDetails, RenderInput, RenderOptions, render } from "../../src";

export type Recording = {
  pdf: boolean;
  node: RenderInput;
  options: RenderOptions;
  fonts?: Omit<FontDetails, "data">[];
  images?: string[];
};

export async function replay(call: Recording, extra?: RenderOptions): Promise<Uint8Array> {
  const { pdf, node, options, fonts, images } = call;
  const root = process.env.RELEASE;
  const pkg = pdf ? "takumi-pdf" : "takumi-js";
  const entry = root
    ? Bun.resolveSync(pkg, root + "/")
    : pdf
      ? "../../../takumi-pdf-js/bundlers/bun.mjs"
      : "../../dist/index.mjs";
  const draw: typeof render = (await import(entry)).render;
  return draw(node, {
    ...options,
    ...(extra && "renderer" in extra ? { renderer: extra.renderer, signal: extra.signal } : {}),
    fonts: fonts?.map((face) => ({ ...face, data: font })),
    images: { sources: images?.map((src) => ({ src, data: image })), fetch: (url) => fetch(url) },
  });
}

if (import.meta.main) {
  await Bun.write(Bun.stdout, await replay(await Bun.stdin.json()));
}
