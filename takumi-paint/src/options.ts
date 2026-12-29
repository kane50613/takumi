import type { PaintOptions, PrepareOptions } from "./export";

/** The options `paint` and `prepare` have. This record fails to compile when an option is added. */
export const optionNames: Record<keyof PaintOptions | keyof PrepareOptions, true> = {
  colorScheme: true,
  css: true,
  devicePixelRatio: true,
  fontFamilies: true,
  fonts: true,
  height: true,
  images: true,
  jsx: true,
  graphemeImages: true,
  lang: true,
  loadFallbacks: true,
  onWarning: true,
  signal: true,
  width: true,
};
