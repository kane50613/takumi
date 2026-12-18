import { type Mock, mock, spyOn } from "bun:test";
import type { RendererOptions } from "../../src/types";
import type { BindingRenderer } from "./cache";

/** A binding's `Renderer` with every render entry point, as the resource suites drive it. */
export type ResourceRenderer = new (options?: RendererOptions) => InstanceType<BindingRenderer> & {
  renderSvg(source: unknown, options?: object): Promise<unknown>;
  measure(source: unknown, options?: object): Promise<unknown>;
  renderAnimation(options: object): Promise<unknown>;
};

export const sansData: ArrayBuffer = await Bun.file(
  "../assets/fonts/geist/Geist[wght].woff2",
).arrayBuffer();
export const monoData: ArrayBuffer = await Bun.file(
  "../assets/fonts/geist/GeistMono[wght].woff2",
).arrayBuffer();
export const cjkData: ArrayBuffer = await Bun.file(
  "../assets/fonts/noto-sans/NotoSansTC-VariableFont_wght.woff2",
).arrayBuffer();

/** A node as {@link line} builds it. */
export type LineNode = { tagName: string; style: string; children: string };

/** A node of a fixed size that draws `content`, in `fontFamily` when given. */
export const line = (content: string, fontFamily?: string): LineNode => ({
  tagName: "div",
  style: `width: 128px; height: 64px; font-size: 24px; background-color: #fff${
    fontFamily ? `; font-family: ${fontFamily}` : ""
  }`,
  children: content,
});

export const lineOptions: { readonly width: 128; readonly height: 64 } = { width: 128, height: 64 };

/** A font whose bytes load on demand, counted by `data`. */
export type LazyFont = {
  name: string;
  key: string;
  unicodeRange: [number, number][];
  data: Mock<() => ArrayBuffer>;
};

/** A font of `name` whose bytes `data` loads on demand, serving `unicodeRange`. */
export const lazyFont = (
  name: string,
  data: ArrayBuffer,
  unicodeRange: [number, number][] = [[0x20, 0x7e]],
): LazyFont => ({
  name,
  key: `${name} ${unicodeRange.join()}`,
  unicodeRange,
  data: mock(() => data),
});

/** Silences `console.warn`, returning a function that lists the messages it received. */
export const printed = (): (() => string[]) => {
  const warn = spyOn(console, "warn").mockImplementation(() => {});

  return () => warn.mock.calls.map(([message]) => String(message));
};

/** A 2 by 2 image a fake `fetch` answers for any image. */
export const tinyPng = async (Renderer: ResourceRenderer): Promise<Uint8Array<ArrayBuffer>> =>
  Uint8Array.from(
    await new Renderer().render(
      { tagName: "div", style: "width: 2px; height: 2px; background-color: red" },
      { width: 2, height: 2 },
    ),
  );
