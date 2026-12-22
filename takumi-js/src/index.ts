// Every name here is public, so a name joins only with a reason.

export {
  Bitmap,
  defaultFallbacks,
  fontFromUrl,
  fromV2Node,
  googleFonts,
  html,
  isTakumiError,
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
  StrictOption,
  TakumiErrorCode,
  TakumiWarning,
} from "@takumi-rs/bindings-js/tools";
/** @deprecated A v2 node tree. Convert it with `fromV2Node`, which goes away in v4. */
export type { ContainerNode, ImageNode, Node, TextNode } from "@takumi-rs/bindings-js/tools";
export type {
  AnimationOutputFormat,
  CacheMode,
  DitheringAlgorithm,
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
  SharedCacheKind,
  SharedCacheOptions,
  SharedCacheStats,
} from "@takumi-rs/bindings-js";
export { cache, fromHtml, measure, render, renderAnimation } from "./shared";
export type {
  AnimationScene,
  ImageRenderOptions,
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
// `TextNode` and `ImageNode` already name the deprecated v2 node types, so the paint tree's nodes
// take a `Paint` prefix here. `takumi-paint` exports them under their old names.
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
  Font,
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
