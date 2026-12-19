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
  CacheKind,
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
  type DownloadsOptions,
  type TakumiWarning,
} from "@takumi-rs/bindings-js/tools";
export type {
  AnimationRule,
  CssInput,
  Declarations,
  LayerRule,
  MediaRule,
  StyleRule,
  SupportsRule,
} from "@takumi-rs/bindings-js/tools";
export type { Cache, SharedCacheKind, SharedCacheOptions, SharedCacheStats } from "./cache";
export type { AnimationScene, ImagesInput, RenderInput } from "./render";

declare module "react" {
  interface DOMAttributes<T> {
    tw?: string;
  }
}

export * from "@takumi-rs/bindings-js/tools";
