import { documentNames, type OptionNames, optionNames } from "@takumi-rs/bindings-js";
import type { MeasureOptions, PrepareOptions, RenderOptions } from "./export";

export const measureOptionNames: OptionNames<MeasureOptions> = optionNames<MeasureOptions>()({
  ...documentNames,
  jsx: true,
  landscape: true,
  size: true,
  viewport: true,
});

export const prepareOptionNames: OptionNames<PrepareOptions> = optionNames<PrepareOptions>()({
  ...measureOptionNames,
  footer: true,
  header: true,
  margin: true,
  pageRanges: true,
  pages: true,
});

export const renderOptionNames: OptionNames<RenderOptions> = optionNames<RenderOptions>()({
  ...prepareOptionNames,
  attachments: true,
  backgroundColor: true,
  metadata: true,
  onLayout: true,
  outline: true,
  pdfa: true,
  tagged: true,
  uncoveredText: true,
});

export const pdfOptionHints: Record<string, string> = {
  page: "Pass `size`, `landscape`, and `margin` at the top level, or set them in a CSS `@page` rule. `pages` is for per-page `header` and `footer` overrides.",
};

export const measureOptionHints: Record<string, string> = {
  page: "Pass `size` and `landscape` at the top level, or set them in a CSS `@page` rule.",
};
