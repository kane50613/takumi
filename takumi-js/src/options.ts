import type { RenderAnimationOptions, RenderOptions, RenderSvgOptions } from "./render";
import type { ImageResponseOptions } from "./response";

/** The names the members of the union `T` have. */
type NamesOf<T> = T extends unknown ? keyof T : never;

/** The options every entry point has. These records fail to compile when an option is added. */
const shared: Record<
  NamesOf<RenderOptions> & NamesOf<RenderSvgOptions> & NamesOf<RenderAnimationOptions>,
  true
> = {
  colorScheme: true,
  css: true,
  emoji: true,
  fontFamilies: true,
  fonts: true,
  graphemeImages: true,
  height: true,
  images: true,
  jsx: true,
  keyframes: true,
  lang: true,
  loadFallbackFonts: true,
  loadFallbacks: true,
  module: true,
  renderer: true,
  signal: true,
  stylesheets: true,
  width: true,
};

export const renderOptionNames: Record<NamesOf<RenderOptions>, true> = {
  ...shared,
  devicePixelRatio: true,
  dithering: true,
  drawDebugBorder: true,
  format: true,
  lossless: true,
  quality: true,
  timeMs: true,
};

export const svgOptionNames: Record<NamesOf<RenderSvgOptions>, true> = {
  ...shared,
  timeMs: true,
};

export const animationOptionNames: Record<NamesOf<RenderAnimationOptions>, true> = {
  ...shared,
  devicePixelRatio: true,
  drawDebugBorder: true,
  format: true,
  fps: true,
  lossless: true,
  quality: true,
  scenes: true,
};

export const imageResponseOptionNames: Record<NamesOf<ImageResponseOptions>, true> = {
  ...renderOptionNames,
  headers: true,
  onError: true,
  status: true,
  statusText: true,
};
