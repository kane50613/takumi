import type * as shared from "../render";
import type * as renderer from "../renderer";
import type { WasmRendererChoice } from "../portable";

export * from "../common";
export { cache, createRenderer, measure, fromHtml, render, renderAnimation } from "../portable";
export type { WasmRendererChoice, WasmRendererOptions } from "../portable";
export { ImageResponse, type ImageResponseOptions, type ImageResponseResult } from "./response";

export type RenderOptions = shared.RenderOptions<WasmRendererChoice>;
export type ImageRenderOptions = shared.ImageRenderOptions<WasmRendererChoice>;
export type SvgRenderOptions = shared.SvgRenderOptions<WasmRendererChoice>;
export type RenderAnimationOptions = shared.RenderAnimationOptions<WasmRendererChoice>;
/** A WebAssembly renderer from `createRenderer`. */
export type Renderer = renderer.Renderer<Record<never, never>>;
