export type EmojiType = "twemoji" | "blobmoji" | "noto" | "openmoji" | "fluent" | "fluentFlat";

const ZERO_WIDTH_JOINER = "\u200D";
const EMOJI_VARIATION_SELECTOR = "\uFE0F";

function getIconCode(char: string) {
  const c = char.includes(ZERO_WIDTH_JOINER) ? char : char.replaceAll(EMOJI_VARIATION_SELECTOR, "");

  return [...c].map((ch) => ch.codePointAt(0)?.toString(16)).join("-");
}

/** Where each provider keeps its SVGs, and the file it names an emoji's code with. */
const providers: Record<EmojiType, { base: string; file: (code: string) => string }> = {
  twemoji: {
    base: "https://cdn.jsdelivr.net/gh/jdecked/twemoji@17.0.2/assets/svg/",
    file: (code) => `${code.toLowerCase()}.svg`,
  },
  openmoji: {
    base: "https://cdn.jsdelivr.net/npm/@svgmoji/openmoji@2.0.0/svg/",
    file: (code) => `${code.toUpperCase()}.svg`,
  },
  blobmoji: {
    base: "https://cdn.jsdelivr.net/npm/@svgmoji/blob@2.0.0/svg/",
    file: (code) => `${code.toUpperCase()}.svg`,
  },
  noto: {
    base: "https://cdn.jsdelivr.net/gh/googlefonts/noto-emoji@v2.051/svg/",
    file: (code) => `emoji_u${code.toLowerCase().replaceAll("-", "_")}.svg`,
  },
  fluent: {
    base: "https://cdn.jsdelivr.net/gh/shuding/fluentui-emoji-unicode@7a40f1a2d064d76e436813edc0f09b6c8cde5da8/assets/",
    file: (code) => `${code.toLowerCase()}_color.svg`,
  },
  fluentFlat: {
    base: "https://cdn.jsdelivr.net/gh/shuding/fluentui-emoji-unicode@7a40f1a2d064d76e436813edc0f09b6c8cde5da8/assets/",
    file: (code) => `${code.toLowerCase()}_flat.svg`,
  },
};

/**
 * The URL of the SVG the emoji set `type` draws `icon` with.
 *
 * @internal
 */
export function getEmojiUrl(icon: string, type: EmojiType): string {
  const { base, file } = providers[type];

  return `${base}${file(getIconCode(icon))}`;
}

/** Whether `url` is a provider's emoji SVG, excluding URLs with `..` that resolve outside `base`. */
export function isEmojiImageUrl(url: string): boolean {
  return (
    URL.canParse(url) &&
    new URL(url).href === url &&
    Object.values(providers).some(({ base }) => url.startsWith(base))
  );
}
