import type { SourceExtras } from "./prepared";

type Layout =
  | keyof SourceExtras
  | "colorScheme"
  | "css"
  | "height"
  | "keyframes"
  | "lang"
  | "stylesheets"
  | "width";
type Pixels = Layout | "devicePixelRatio" | "drawDebugBorder" | "format" | "lossless" | "quality";
const shared: Record<Layout, true> = {
  colorScheme: true,
  css: true,
  fontFamilies: true,
  fonts: true,
  graphemeImages: true,
  height: true,
  images: true,
  keyframes: true,
  lang: true,
  loadFallbackFonts: true,
  loadFallbacks: true,
  onWarning: true,
  signal: true,
  stylesheets: true,
  width: true,
};

const render: Record<Pixels | "dithering" | "timeMs", true> = {
  ...shared,
  devicePixelRatio: true,
  dithering: true,
  drawDebugBorder: true,
  format: true,
  lossless: true,
  quality: true,
  timeMs: true,
};

const svg: Record<Layout | "timeMs", true> = {
  ...shared,
  timeMs: true,
};

const animation: Record<Pixels | "fps" | "scenes", true> = {
  ...shared,
  devicePixelRatio: true,
  drawDebugBorder: true,
  format: true,
  fps: true,
  lossless: true,
  quality: true,
  scenes: true,
};

/** The raster options shared with takumi-js, which checks the keys against its public types. */
export const backendNames: {
  render: typeof render;
  renderAsDataUrl: typeof render;
  measure: typeof render;
  renderSvg: typeof svg;
  renderAnimation: typeof animation;
} = {
  render,
  renderAsDataUrl: render,
  measure: render,
  renderSvg: svg,
  renderAnimation: animation,
};
