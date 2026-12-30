import { documentNames, type OptionNames, optionNames } from "@takumi-rs/bindings-js";
import type { PaintOptions, PrepareOptions } from "./export";

type Options = PaintOptions | PrepareOptions;

/** The options `paint` and `prepare` have. */
export const names: OptionNames<Options> = optionNames<Options>()({
  ...documentNames,
  colorScheme: true,
  devicePixelRatio: true,
  height: true,
  jsx: true,
  width: true,
});
