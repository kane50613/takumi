export type {
  ContainerNode,
  FetchOptions,
  ImageNode,
  Node,
  NodeAttributes,
  NodeMetadata,
  RgbaImage,
  ReactElementLike,
  TextNode,
} from "@takumi-rs/bindings-js/tools";
export type {
  AnimationOutputFormat,
  CacheMode,
  CacheOptions,
  CacheStats,
  DitheringAlgorithm,
  Font,
  FontDetails,
  FontLoader,
  ImageSource,
  MeasuredNode,
  MeasuredTextRun,
  DefaultFallbacksOptions,
  Fallback,
  FallbackAsset,
  FallbacksLoader,
  OutputFormat,
} from "@takumi-rs/core";
export {
  defaultFallbacks,
  isTakumiError,
  TakumiError,
  type TakumiErrorCode,
  type LogEntry,
  type LogLevel,
  type LoggerOptions,
  logger,
  type TakumiWarning,
} from "@takumi-rs/bindings-js/tools";
export { cacheStats } from "./cache";
export { measure, render, renderAnimation, renderSvg } from "./render";

export type {
  AnimationScene,
  ImagesInput,
  RenderAnimationOptions,
  RenderInput,
  RenderOptions,
  RenderSvgOptions,
} from "./render";
export type {
  AnimationRule,
  CssInput,
  Declarations,
  LayerRule,
  MediaRule,
  StyleRule,
  SupportsRule,
} from "@takumi-rs/bindings-js/tools";

declare module "react" {
  interface DOMAttributes<T> {
    tw?: string;
  }
}
