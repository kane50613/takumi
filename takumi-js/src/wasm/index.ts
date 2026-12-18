import type * as shared from "../render";
import type { WasmRendererChoice } from "../portable";

export * from "../common";
export { cache, measure, render, renderAnimation, renderSvg } from "../portable";
export type { WasmRendererChoice } from "../portable";
export { ImageResponse, type ImageResponseOptions, type ImageResponseResult } from "./response";
export { init, Renderer } from "@takumi-rs/wasm";

export type RenderOptions = shared.RenderOptions<WasmRendererChoice>;
export type RenderSvgOptions = shared.RenderSvgOptions<WasmRendererChoice>;
export type RenderAnimationOptions = shared.RenderAnimationOptions<WasmRendererChoice>;
