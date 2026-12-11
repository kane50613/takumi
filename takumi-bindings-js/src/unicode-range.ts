/**
 * The `unicodeRange` a font descriptor declares.
 *
 * @internal
 */
export function unicodeRangeOf(font: unknown): [number, number][] {
  if (typeof font !== "object" || font === null) {
    return [];
  }

  if ("unicodeRange" in font && Array.isArray(font.unicodeRange)) {
    return font.unicodeRange;
  }

  return [];
}
