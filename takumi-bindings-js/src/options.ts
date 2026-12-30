import type { SourceExtras } from "./prepared";

/** A table with every name the members of the union `T` have. */
export type OptionNames<T> = Record<T extends unknown ? keyof T : never, true>;

/** Takes a table with every option of `T`. A name `T` lacks is an error too, though a spread brings it. */
export function optionNames<T>(): <K extends OptionNames<T>>(
  names: K & Record<Exclude<keyof K, keyof OptionNames<T>>, never>,
) => OptionNames<T> {
  return (names) => names;
}

/** The options every call that takes a document has. */
export const documentNames: OptionNames<
  Omit<SourceExtras, "loadFallbackFonts"> & { css: unknown; lang: unknown }
> = {
  css: true,
  fontFamilies: true,
  fonts: true,
  graphemeImages: true,
  images: true,
  lang: true,
  loadFallbacks: true,
  onWarning: true,
  signal: true,
};
