import { backendNames } from "@takumi-rs/bindings-js";
import type { RenderAnimationOptions, RenderOptions, RenderSvgOptions } from "./render";
import type { ImageResponseOptions } from "./response";

/** The names the members of the union `T` have. */
type NamesOf<T> = T extends unknown ? keyof T : never;

const managed = { emoji: true, jsx: true, module: true, renderer: true } satisfies Record<
  string,
  true
>;

export const renderOptionNames: Record<NamesOf<RenderOptions>, true> = {
  ...backendNames.render,
  ...managed,
};

export const svgOptionNames: Record<NamesOf<RenderSvgOptions>, true> = {
  ...backendNames.renderSvg,
  ...managed,
};

export const animationOptionNames: Record<NamesOf<RenderAnimationOptions>, true> = {
  ...backendNames.renderAnimation,
  ...managed,
};

export const imageResponseOptionNames: Record<NamesOf<ImageResponseOptions>, true> = {
  ...renderOptionNames,
  headers: true,
  onError: true,
  status: true,
  statusText: true,
};
