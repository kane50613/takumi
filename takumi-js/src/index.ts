// Every name here is public, so a name joins only with a reason.

export {
  Bitmap,
  defaultFallbacks,
  fontFromUrl,
  googleFonts,
  html,
  TakumiError,
} from "@takumi-rs/bindings-js/tools";
export type {
  BitmapProps,
  Child,
  CssInput,
  DefaultFallbacksOptions,
  Element,
  ElementTree,
  Fragment,
  EmojiType,
  EscapedHtml,
  Fallback,
  FallbackAsset,
  FallbacksLoader,
  FetchOptions,
  FontSubset,
  GenericFontFamily,
  GoogleFontFamily,
  GoogleFontsOptions,
  HtmlValue,
  RenderInput,
  RgbaImage,
  TakumiErrorCode,
  TakumiWarning,
} from "@takumi-rs/bindings-js/tools";
export type {
  AnimationOutputFormat,
  CacheMode,
  DitheringAlgorithm,
  Font,
  FontDetails,
  FontLoader,
  ImageLoader,
  ImageSource,
  MeasuredNode,
  MeasuredTextRun,
  OutputFormat,
} from "@takumi-rs/core";
export type {
  Cache,
  SharedCacheKind as CacheKind,
  SharedCacheOptions as CacheOptions,
  SharedCacheStats as CacheStats,
} from "@takumi-rs/bindings-js";
export { cache, fromHtml, measure, render, renderAnimation } from "./shared";
export type {
  AnimationScene,
  ImagesInput,
  RenderAnimationOptions,
  RenderOptions,
  SvgRenderOptions,
} from "./render";
export { Renderer, type RendererOptions } from "./renderer";
export { ImageResponse, type ImageResponseOptions, type ImageResponseResult } from "./response";

export { measurePdf, renderPdf, type MeasurePdfOptions, type RenderPdfOptions } from "./pdf";
export { PageNumber, TargetPageNumber, TotalPages } from "@takumi-rs/bindings-js/pdf";
export type {
  ArchivalAttachment,
  Attachment,
  BandInput,
  CounterProps,
  CounterStyle,
  Dimensions,
  MeasuredSize,
  PageMargin,
  PageMarginSide,
  PageOverrideInput,
  PageRange,
  PageRulesInput,
  PageSize,
  PageSizeName,
  PdfMetadata,
  UncoveredText,
  ViewportInput,
  XmpProperty,
  XmpSchema,
} from "@takumi-rs/bindings-js/pdf";

export { paint } from "./paint";
// `Font` already names a font to load, and `takumi-js/helpers` keeps `TextNode` and `ImageNode` for
// 2.x node trees, so the paint tree's take a `Paint` prefix here. `takumi-paint` exports them under their old names.
export type {
  BlendMode,
  BoxNode,
  ColorStop,
  CornerRadii,
  DecodedImage,
  Drawable,
  Effects,
  ElementInfo,
  Filter,
  Font as PaintFont,
  Glyph,
  Gradient,
  IgnoredDeclaration,
  ImageNode as PaintImageNode,
  ImagePaint,
  Matrix,
  Paint,
  PaintNode,
  PaintOptions,
  PaintStep,
  PaintTree,
  Point,
  Rect,
  Rgba,
  Role,
  Sampling,
  SerializedPaintTree,
  Shape,
  Spread,
  Stroke,
  TextNode as PaintTextNode,
  TextRun,
} from "@takumi-rs/wasm/paint";

declare module "react" {
  interface DOMAttributes<T> {
    tw?: string;
  }
}
