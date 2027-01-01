import type { GoogleFontShapeFamilies, GoogleFontShapes } from "./google-fonts-catalog";
import type { CacheMode, Node } from "./types";
import { type FetchOptions, shownUrl, withSourceUrl } from "./fetch";
import { fetchBytes } from "./fetch/bytes";
import { defaultStore } from "./fetch/store";
import { loadFontStylesheet, type StylesheetCache } from "./fonts/cache";
import { cssDeclarations, cssTokens, cssUrls, fontFaceBlocks } from "./css";
import { decodeHtmlEntities } from "./html/entities";
import { unicodeRangeOf } from "./unicode-range";

type FontStyle = "normal" | "italic";

/** CSS generic family keywords a font can claim. */
export type GenericFontFamily =
  | "serif"
  | "sans-serif"
  | "monospace"
  | "cursive"
  | "fantasy"
  | "system-ui"
  | "ui-serif"
  | "ui-sans-serif"
  | "ui-monospace"
  | "ui-rounded"
  | "emoji"
  | "math"
  | "fangsong";
type WeightRange = `${number}..${number}`;
type AxisValue = number | WeightRange;

// One branch per distinct weight/style/axis shape, not per family: same-shape families are
// indistinguishable here, so grouping keeps this union ~13x smaller for the checker.
type KnownGoogleFontFamily = {
  [S in keyof GoogleFontShapes]: {
    name: GoogleFontShapeFamilies[S];
    /** `400`, `[400, 700]`, or a range like `"100..900"` for the variable font. @default 400 */
    weight?: GoogleFontShapes[S]["weight"] | GoogleFontShapes[S]["weight"][] | WeightRange;
    /** `"normal"`, `"italic"`, or both. @default "normal" */
    style?: GoogleFontShapes[S]["style"] | GoogleFontShapes[S]["style"][];
    /** Variable axes to vary, each at a value or `"min..max"` range, e.g. `{ opsz: "14..32" }`. */
    axes?: [GoogleFontShapes[S]["axis"]] extends [never]
      ? never
      : Partial<Record<GoogleFontShapes[S]["axis"], AxisValue>>;
    /** CSS generic family the loaded subsets claim, e.g. `"monospace"`. */
    generic?: GenericFontFamily;
  };
}[keyof GoogleFontShapes];

type GoogleFontName = GoogleFontShapeFamilies[keyof GoogleFontShapeFamilies];

/** One family to load: a name at weight 400, or an object naming its weights, styles, and axes. */
export type GoogleFontFamily =
  | GoogleFontName
  | (string & {})
  | KnownGoogleFontFamily
  | {
      name: GoogleFontName | (string & {});
      weight?: number | number[] | WeightRange;
      style?: FontStyle | FontStyle[];
      axes?: Record<string, AxisValue>;
      /** CSS generic family the loaded subsets claim, e.g. `"monospace"`. */
      generic?: GenericFontFamily;
    };

export type GoogleFontsOptions = FetchOptions & {
  /** The families to load, each as a name or a name plus its weight/style axis. */
  families: GoogleFontFamily[];
  /** `font-display` strategy passed through to the CSS request. */
  display?: "auto" | "block" | "swap" | "fallback" | "optional";
  /**
   * The only characters to load. Google then answers with one file for each face, holding these
   * characters and the ones shaping them needs. Past 6000 characters once URL-encoded, the request
   * leaves `text` out and loads the `unicode-range` subsets instead.
   */
  text?: string;
  /**
   * Whether a renderer keeps each subset once the render that loads it settles. With `text`,
   * `"auto"` lets each subset go then, as `"none"` does, since a `text` subset rarely serves
   * another render.
   * @default "auto"
   */
  cacheMode?: CacheMode;
  /** CSS promise cache, in place of the store that keeps the font files. Signals and URL policies bypass it. */
  cache?: StylesheetCache;
  /** The css2 endpoint, Google Fonts by default, or a mirror such as `https://fonts.bunny.net/css2`. */
  baseUrl?: string;
};

const GOOGLE_FONTS_CSS = "https://fonts.googleapis.com/css2";

/**
 * The longest URL-encoded `text` a css2 request carries. Google answered a 7244-character `text`
 * with one file and a 7694-character one with every `unicode-range` subset.
 */
const MAX_TEXT_LENGTH = 6000;
const MAX_GOOGLE_FONTS_URL_LENGTH = 8192;

/** The css2 `text` parameter for `text`, each character once and sorted so equal sets share a URL. */
function textParameter(text: string): string | undefined {
  const characters = [...new Set(text)].sort().join("");
  const encoded = new URLSearchParams({ text: characters }).toString().length - "text=".length;

  return characters && encoded <= MAX_TEXT_LENGTH ? characters : undefined;
}

const listOf = <T>(value: T | T[]): T[] => (Array.isArray(value) ? value : [value]);

/** The css2 `family` parameter. Plain parameters, since relating the ~2000-member GoogleFontFamily union overflows tsc (TS2590). */
function familyValue(
  name: string,
  weight: number | string | number[] = 400,
  style: string | string[] = "normal",
  customAxes: Record<string, number | string> = {},
) {
  const weights = [...new Set(listOf(weight).map(String))];
  const styles = listOf(style);
  const hasItalic = styles.includes("italic");
  const { ital: _ital, wght: _wght, ...axes } = customAxes;
  const tags = [...(hasItalic ? ["ital"] : []), ...Object.keys(axes), "wght"].sort();
  const tuples = (hasItalic && styles.includes("normal") ? [0, 1] : [1])
    .flatMap((ital) =>
      weights.map((wght) => {
        const values: Record<string, number | string> = { ...axes, ital, wght };

        return tags.map((tag) => values[tag]).join(",");
      }),
    )
    .sort();

  return `${name}:${tags.join(",")}@${tuples.join(";")}`;
}

function buildUrl(options: GoogleFontsOptions, text: string | undefined) {
  const url = new URL(options.baseUrl ?? GOOGLE_FONTS_CSS);

  const families = new Set(
    options.families.map((family) =>
      typeof family === "string"
        ? familyValue(family)
        : familyValue(family.name, family.weight, family.style, family.axes),
    ),
  );
  for (const family of families) {
    url.searchParams.append("family", family);
  }
  if (options.display) {
    url.searchParams.set("display", options.display);
  }
  if (text) {
    url.searchParams.set("text", text);
  }

  const address = url.toString();
  if (address.length > MAX_GOOGLE_FONTS_URL_LENGTH) {
    throw new Error(`Google Fonts URL exceeds the ${MAX_GOOGLE_FONTS_URL_LENGTH}-byte limit.`);
  }

  return address;
}

type SubsetFace = Pick<FontSubset, "name" | "weight" | "style" | "unicodeRange"> & {
  subset: string;
  url: string;
};

/** A loaded font subset, ready to hand to a renderer's `fonts`. */
export type FontSubset = {
  /** The family authors reference in `font-family`, shared by every subset of it. */
  name: string;
  /** Stable dedup key (`"{name} {subset}:{weight}:{style}:{range}:{generic}"`, then `:{text}` with `text`), independent of the rotating woff2 URL. */
  key: string;
  weight?: number;
  style?: string;
  /** Inclusive codepoint ranges from the face's `unicode-range`; empty covers everything. */
  unicodeRange: [number, number][];
  /** CSS generic family the subset claims, from the family's `generic` option. */
  generic?: GenericFontFamily;
  /** Whether a renderer keeps the subset after the render that loads it settles. */
  cache?: CacheMode;
  /** Fetches the subset bytes. The renderer skips files it has already loaded. */
  data: () => Promise<ArrayBuffer>;
};

/** Parse `U+0460-052F, U+20B4, U+30??` into inclusive `[lo, hi]` codepoint ranges. */
function parseUnicodeRange(value: string): [number, number][] {
  return value.split(",").flatMap((raw): [number, number][] => {
    const token = raw.trim().replace(/^U\+/i, "");
    const [lo, hi = lo] = token.includes("?")
      ? [token.replaceAll("?", "0"), token.replaceAll("?", "F")]
      : token.split("-");

    return lo && hi ? [[parseInt(lo, 16), parseInt(hi, 16)]] : [];
  });
}

/** The family a `font-family` descriptor names, a string or bare words. */
function familyNameOf(value: string): string {
  const [first] = cssTokens(value);

  return (first?.type === "string" ? first.value : value).trim();
}

/**
 * The face of each `@font-face` block with its subset label. The faces that share a variable font's
 * file are one weightless face, so the renderer drives its `wght` axis instead of pinning every
 * weight to the default.
 */
function parseSubsetFaces(css: string): SubsetFace[] {
  const faces = new Map<string, SubsetFace>();
  let index = 0;

  for (const { label, body } of fontFaceBlocks(css)) {
    const descriptors = new Map(
      [...cssDeclarations(body)].map(({ name, value }) => [name.toLowerCase(), value]),
    );
    const [url] = cssUrls(descriptors.get("src") ?? "");
    const name = familyNameOf(descriptors.get("font-family") ?? "");

    if (!url || !name) {
      continue;
    }

    const weights = descriptors.get("font-weight")?.match(/^(\d+)(?:\s+(\d+))?/);
    const weight = weights && !weights[2] ? Number(weights[1]) : undefined;
    const known = faces.get(url);

    faces.set(url, {
      ...(known ?? {
        name,
        subset: label || `subset-${index}`,
        url,
        style: descriptors.get("font-style")?.match(/^[a-z]+/i)?.[0],
        // No `unicode-range` (e.g. a full static font) means the face covers everything.
        unicodeRange: parseUnicodeRange(descriptors.get("unicode-range") ?? ""),
      }),
      weight: known && known.weight !== weight ? undefined : weight,
    });
    index += 1;
  }

  return [...faces.values()];
}

/** Content trees, HTML markup, or strings whose codepoints count, character references decoded too. */
export type CodepointSource = string | Node | (string | Node)[];

/**
 * Every character the predefined list markers can generate, mirroring `MARKER_CHARACTERS` in takumi-core.
 *
 * @deprecated Renderers read the characters markers generate themselves.
 */
export const LIST_MARKER_CHARACTERS =
  "•◦■▪▸◂▾ 0123456789.-abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ";

/** @deprecated Renderers pick font subsets from the text they lay out. */
export function collectCodepoints(source: CodepointSource): Set<number> {
  const codepoints = new Set<number>();

  const add = (text: string) => {
    for (const ch of text) {
      codepoints.add(ch.codePointAt(0) as number);
    }
  };
  const walk = (node: string | Node) => {
    if (typeof node === "string") {
      add(node);
      add(decodeHtmlEntities(node));
    } else if (node.type === "text") {
      add(node.text);
    } else if (node.type === "container") {
      node.children?.forEach(walk);
    }
  };

  if (Array.isArray(source)) {
    source.forEach(walk);
  } else {
    walk(source);
  }

  return codepoints;
}

/** Whether any of the ascending `codepoints` falls in `ranges`; no ranges covers everything. */
function rangesCover(ranges: [number, number][], codepoints: Uint32Array): boolean {
  return (
    ranges.length === 0 ||
    ranges.some(([lo, hi]) => {
      const first = codepoints[lowerBound(codepoints, lo)];

      return first !== undefined && first <= hi;
    })
  );
}

/** The index of the first of the ascending `values` at or above `target`. */
function lowerBound(values: Uint32Array, target: number): number {
  let low = 0;
  let high = values.length;

  while (low < high) {
    const middle = (low + high) >>> 1;

    if ((values[middle] ?? target) < target) {
      low = middle + 1;
    } else {
      high = middle;
    }
  }

  return low;
}

/** @deprecated Pass the fonts to a render, which picks the subsets its text uses. */
export function subsetFonts<T>({ fonts, source }: { fonts: T[]; source: CodepointSource }): T[] {
  const codepoints = Uint32Array.from(collectCodepoints(source)).sort();

  return fonts.filter((font) => rangesCover(unicodeRangeOf(font), codepoints));
}

/** A loader that fetches the font at `url` on demand, its name, weight, and style read from the file. */
export function fontFromUrl(
  url: string,
  {
    optional,
    ...options
  }: FetchOptions & {
    /** Lets a render go on without the font when it fails to download or decode. */
    optional?: boolean;
  } = {},
): { key: string; optional?: boolean; data: () => Promise<ArrayBuffer> } {
  return {
    key: url,
    ...(optional ? { optional } : {}),
    data: withSourceUrl(async () => {
      try {
        return await fetchBytes(url, { ...options, store: defaultStore(options.fetch) });
      } catch (error) {
        if (
          !options.fetch &&
          error !== options.signal?.reason &&
          error instanceof TypeError &&
          !/^[a-z][a-z\d+.-]*:/i.test(url.trim())
        ) {
          throw new TypeError(
            `Cannot fetch relative font path "${shownUrl(url)}". Pass a full http(s) URL, or read the file and pass its bytes in { data }.`,
            { cause: error },
          );
        }

        throw error;
      }
    }, url),
  };
}

/**
 * Loads Google Fonts families in one request, as `unicode-range` subsets a render downloads only
 * when its text uses them, or with `text`, as one file for each face holding those characters.
 *
 * @example
 * const fonts = await googleFonts(["Inter", "Noto Sans JP"]);
 * await render(element, { width, height, fonts });
 */
export async function googleFonts(
  options: GoogleFontsOptions | GoogleFontFamily[],
): Promise<FontSubset[]> {
  if (Array.isArray(options)) {
    options = { families: options };
  }

  if (options.families.length === 0) {
    return [];
  }

  const { cache, cacheMode, ...fetchOptions } = options;
  const download = { ...fetchOptions, store: defaultStore(options.fetch) };
  const text = options.text === undefined ? undefined : textParameter(options.text);
  const policy = text ? "none" : cacheMode;
  const { css, base } = await loadFontStylesheet(buildUrl(options, text), { ...download, cache });

  // css2 orders faces its own way. Restore the requested family order, which a render without
  // `fontFamilies` falls back through.
  const names = options.families.map((family) =>
    typeof family === "string" ? family : family.name,
  );
  const generics = new Map<string, GenericFontFamily>();

  for (const family of options.families) {
    if (typeof family !== "string" && family.generic) {
      generics.set(family.name, family.generic);
    }
  }

  const orderOf = ({ name }: SubsetFace) => Math.max(names.lastIndexOf(name), 0);

  return parseSubsetFaces(css)
    .sort((a, b) => orderOf(a) - orderOf(b))
    .map(({ url, subset, ...face }) => {
      const generic = generics.get(face.name);
      const range = face.unicodeRange.map(([lo, hi]) => `${lo}-${hi}`).join(",");
      const coverage = [
        `${face.name} ${subset}`,
        face.weight ?? "",
        face.style ?? "",
        range,
        generic ?? "",
      ];

      const source = base ? new URL(url, base).href : url;

      return {
        ...face,
        // Stable coverage identity, not the woff2 URL Google may rotate, so the renderer dedups
        // across calls yet never merges two subsets that cover different ranges or characters.
        key: [...coverage, ...(text ? [text] : [])].join(":"),
        generic,
        ...(policy ? { cache: policy } : {}),
        data: withSourceUrl(() => fetchBytes(source, download), source),
      };
    });
}
