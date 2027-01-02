import { documentNames, type OptionNames, optionNames } from "@takumi-rs/bindings-js";
import type { MeasureOptions, PdfMetadata, PrepareOptions, RenderOptions } from "./export";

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

export const metadataOptionNames: Record<keyof PdfMetadata | "onWarning", true> = {
  title: true,
  description: true,
  authors: true,
  keywords: true,
  creator: true,
  creationDate: true,
  xmp: true,
  onWarning: true,
};

export const pdfOptionHints: Record<string, string> = {
  page: "Pass `size`, `landscape`, and `margin` at the top level, or set them in a CSS `@page` rule. `pages` is for per-page `header` and `footer` overrides.",
  bookmarks: "Use `outline: true` to generate PDF bookmarks from headings.",
  format: 'Use `size` for the paper size (for example `"a4"` or `"letter"`).',
  pdfA: 'Use `pdfa` (all lowercase) for PDF/A conformance, such as `pdfa: "3b"`.',
  conformance:
    'Use `pdfa` (for example `"3b"`) and `tagged` (for example `"ua1"`) for PDF conformance.',
  width:
    "Pass `size: { width, height }` for paged output or `viewport: { width, height }` for a single page.",
  height:
    "Pass `size: { width, height }` for paged output or `viewport: { width, height }` for a single page.",
};

export const measureOptionHints: Record<string, string> = {
  page: "Pass `size` and `landscape` at the top level, or set them in a CSS `@page` rule.",
  format: 'Use `size` for the paper size (for example `"a4"` or `"letter"`).',
  width:
    "Pass `size: { width, height }` for paged output or `viewport: { width, height }` for a single page.",
  height:
    "Pass `size: { width, height }` for paged output or `viewport: { width, height }` for a single page.",
};

export const metadataOptionHints: Record<string, string> = {
  author: 'Use `authors` (an array of strings), such as `authors: ["Jane Doe"]`.',
  subject: "Use `description` for the PDF subject.",
  language: "Set `lang` at the top level of render options, not inside `metadata`.",
  lang: "Set `lang` at the top level of render options, not inside `metadata`.",
};
