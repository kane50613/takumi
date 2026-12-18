// The names both entries export. Every name here is public, so a name joins only with a reason.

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
export type { AnimationScene, ImagesInput } from "./render";
export type { RendererOptions } from "./renderer";

declare module "react" {
  interface DOMAttributes<T> {
    tw?: string;
  }
}
