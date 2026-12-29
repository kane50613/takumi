import type { Node, CacheStats, RendererOptions } from "@takumi-rs/helpers";
import type { Properties } from "csstype";
import type {
  ImageOptions as RenderOptions,
  AnimationOptions as RenderAnimationOptions,
  VectorOptions as SvgRenderOptions,
  ListedFont,
  Font,
  RegisteredFamily,
  RenderNeeds,
  MeasuredNode,
} from "@takumi-rs/bindings-js";
export type {
  CacheMode,
  CacheKindStats,
  CacheMemoryStats,
  CacheOptions,
  CacheStats,
  RendererOptions,
  ContainerNode,
  ImageNode,
  Node,
  NodeMetadata,
  RgbaImage,
  TextNode,
  CssInput,
} from "@takumi-rs/helpers";
export type {
  ImageOptions as RenderOptions,
  AnimationOptions as RenderAnimationOptions,
  VectorOptions as SvgRenderOptions,
  Keyframes,
  KeyframesMap,
  KeyframesRuleList,
  AnimationOutputFormat,
  DitheringAlgorithm,
  OutputFormat,
  ImageCacheMode,
  ByteBuf,
  Font,
  FontDetails,
  ImageSource,
  MeasuredNode,
  MeasuredTextRun,
  RegisteredFace,
  RegisteredFamily,
  RenderNeeds,
  IgnoredDeclaration,
  Fallback,
} from "@takumi-rs/bindings-js";

export type KeyframeRule = {
  offsets: number[];
  declarations: Record<string, Properties>;
};

export type KeyframesRule = {
  name: string;
  keyframes: KeyframeRule[];
};

export type AnimationScene = RenderAnimationOptions["scenes"][number];
