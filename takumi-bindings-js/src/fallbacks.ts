import type { EmojiType } from "@takumi-rs/helpers/emoji";
import { getEmojiUrl } from "@takumi-rs/helpers/renderer";
import type { FontLoader } from "./renderer";

type Awaitable<T> = T | Promise<T>;

/** A grapheme no font of a render draws, by the presentation font fallback gives it. */
export type Fallback = { type: "emoji"; grapheme: string } | { type: "text"; grapheme: string };

/** A font that loads with the render, or the image a grapheme draws as. */
export type FallbackAsset =
  | { type: "font"; font: FontLoader }
  | { type: "image"; grapheme: string; src: string };

/**
 * Returns fonts and images for the graphemes no font of a render draws. A grapheme no returned
 * asset covers falls back to the fonts.
 */
export type FallbacksLoader = (fallbacks: Fallback[]) => Awaitable<FallbackAsset[] | undefined>;

/** What {@link defaultFallbacks} loads. */
export type DefaultFallbacksOptions = {
  /** The emoji set each emoji draws from, or `false` to leave emoji to the fonts. @default "twemoji" */
  emoji?: EmojiType | false;
};

/** A {@link FallbacksLoader} drawing each emoji no font draws as an image from an emoji set. */
export function defaultFallbacks({
  emoji = "twemoji",
}: DefaultFallbacksOptions = {}): FallbacksLoader {
  return (fallbacks) =>
    emoji === false
      ? []
      : fallbacks.flatMap((fallback) =>
          fallback.type === "emoji"
            ? [
                {
                  type: "image",
                  grapheme: fallback.grapheme,
                  src: getEmojiUrl(fallback.grapheme, emoji),
                },
              ]
            : [],
        );
}
