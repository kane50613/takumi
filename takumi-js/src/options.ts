import { backendNames, type OptionNames, optionNames } from "@takumi-rs/bindings-js";
import type { RenderAnimationOptions, RenderOptions, RenderSvgOptions } from "./render";
import type { ImageResponseOptions } from "./response";

const managed = { emoji: true, jsx: true, module: true, renderer: true } as const;

export const renderOptionNames: OptionNames<RenderOptions> = optionNames<RenderOptions>()({
  ...backendNames.render,
  ...managed,
});

export const svgOptionNames: OptionNames<RenderSvgOptions> = optionNames<RenderSvgOptions>()({
  ...backendNames.renderSvg,
  ...managed,
});

export const animationOptionNames: OptionNames<RenderAnimationOptions> =
  optionNames<RenderAnimationOptions>()({ ...backendNames.renderAnimation, ...managed });

export const imageResponseOptionNames: OptionNames<ImageResponseOptions> =
  optionNames<ImageResponseOptions>()({
    ...renderOptionNames,
    headers: true,
    onError: true,
    status: true,
    statusText: true,
  });

export const renderOptionHints: Record<string, string> = {
  time: "Use `timeMs` for the animation timestamp in milliseconds.",
  emojiType: "Use `emoji` to choose the emoji set.",
};

export const animationOptionHints: Record<string, string> = {
  emojiType: "Use `emoji` to choose the emoji set.",
};
