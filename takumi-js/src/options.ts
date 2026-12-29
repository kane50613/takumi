import { backendNames } from "@takumi-rs/bindings-js";
import type { RenderAnimationOptions, RenderOptions, RenderSvgOptions } from "./render";
import type { ImageResponseOptions } from "./response";

/** The names the members of the union `T` have. */
type NamesOf<T> = T extends unknown ? keyof T : never;

// A spread bypasses the excess property check on an object literal.
function optionNames<T>() {
  return <K extends Record<NamesOf<T>, true>>(
    names: K & Record<Exclude<keyof K, NamesOf<T>>, never>,
  ) => names;
}

const managed = { emoji: true, jsx: true, module: true, renderer: true } satisfies Record<
  string,
  true
>;

export const renderOptionNames: Record<NamesOf<RenderOptions>, true> = optionNames<RenderOptions>()(
  {
    ...backendNames.render,
    ...managed,
  },
);

export const svgOptionNames: Record<
  NamesOf<RenderSvgOptions>,
  true
> = optionNames<RenderSvgOptions>()({
  ...backendNames.renderSvg,
  ...managed,
});

export const animationOptionNames: Record<
  NamesOf<RenderAnimationOptions>,
  true
> = optionNames<RenderAnimationOptions>()({
  ...backendNames.renderAnimation,
  ...managed,
});

export const imageResponseOptionNames: Record<
  NamesOf<ImageResponseOptions>,
  true
> = optionNames<ImageResponseOptions>()({
  ...renderOptionNames,
  headers: true,
  onError: true,
  status: true,
  statusText: true,
});
