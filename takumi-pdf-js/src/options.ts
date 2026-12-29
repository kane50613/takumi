import type { MeasureOptions, PrepareOptions, RenderOptions } from "./export";

/** The names the members of the union `T` have. */
type NamesOf<T> = T extends unknown ? keyof T : never;

/** What loading fonts and images reads from the options of any call. */
const loadOptionNames: Record<"loadFallbacks" | "signal" | "onWarning", true> = {
  loadFallbacks: true,
  onWarning: true,
  signal: true,
};

/** The options `measure` has. These records fail to compile when an option is added. */
export const measureOptionNames: Record<NamesOf<MeasureOptions>, true> = {
  ...loadOptionNames,
  css: true,
  fontFamilies: true,
  fonts: true,
  images: true,
  jsx: true,
  graphemeImages: true,
  landscape: true,
  lang: true,
  size: true,
  viewport: true,
};

export const prepareOptionNames: Record<NamesOf<PrepareOptions>, true> = {
  ...loadOptionNames,
  ...measureOptionNames,
  footer: true,
  header: true,
  margin: true,
  pageRanges: true,
  pages: true,
};

export const renderOptionNames: Record<NamesOf<RenderOptions>, true> = {
  ...prepareOptionNames,
  attachments: true,
  backgroundColor: true,
  metadata: true,
  onLayout: true,
  outline: true,
  pdfa: true,
  tagged: true,
  uncoveredText: true,
};
