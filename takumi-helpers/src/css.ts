/** A comment, a string, a `url()` with its address, or a single character of CSS. */
export type CssToken = {
  type: "comment" | "string" | "url" | "character";
  value: string;
  start: number;
  end: number;
};

const space = /[\t\n\f\r ]*/y;

function skipSpace(css: string, index: number): number {
  space.lastIndex = index;

  return index + (space.exec(css)?.[0].length ?? 0);
}

/** The next unescaped delimiter, or the end of the input. */
function delimiter(css: string, start: number, mark: string): number {
  for (let index = start; index < css.length; index += 1) {
    if (css[index] === "\\") {
      index += 1;
    } else if (css[index] === mark) {
      return index;
    }
  }

  return css.length;
}

/** Reads a `url()` whose contents start at `from`. One that never closes is no `url()`. */
function readUrl(css: string, start: number, from: number): CssToken | undefined | null {
  const open = skipSpace(css, from);
  const quoted = css[open] === '"' || css[open] === "'";
  const close = quoted ? delimiter(css, open + 1, css.charAt(open)) : delimiter(css, open, ")");
  const end = quoted ? skipSpace(css, close + 1) : close;

  if (css[end] !== ")") {
    // With no unescaped closing parenthesis, later starts cannot form a URL either.
    return quoted ? undefined : null;
  }

  return {
    type: "url",
    value: quoted ? css.slice(open + 1, close) : css.slice(open, close).trim(),
    start,
    end: end + 1,
  };
}

/** Reads `css` once from start to end, so an address in a string or a comment is no `url()`. */
export function* cssTokens(css: string): Generator<CssToken> {
  let moreUrls = true;
  let index = 0;

  while (index < css.length) {
    const start = index;
    const character = css.charAt(start);
    let token: CssToken = { type: "character", value: character, start, end: start + 1 };

    if (character === "/" && css[start + 1] === "*") {
      const close = css.indexOf("*/", start + 2);

      token = {
        type: "comment",
        value: css.slice(start + 2, close < 0 ? undefined : close),
        start,
        end: close < 0 ? css.length : close + 2,
      };
    } else if (character === '"' || character === "'") {
      const close = delimiter(css, start + 1, character);

      token = { type: "string", value: css.slice(start + 1, close), start, end: close + 1 };
    } else if (character === "\\") {
      token = { type: "character", value: css.slice(start, start + 2), start, end: start + 2 };
    } else if (
      (character === "u" || character === "U") &&
      moreUrls &&
      css.slice(start, start + 4).toLowerCase() === "url("
    ) {
      const url = readUrl(css, start, start + 4);
      moreUrls = url !== null;
      token = url ?? token;
    }

    yield token;
    index = token.end;
  }
}

/** CSS escapes in an address, after finding its closing quote or parenthesis. */
function address(value: string): string {
  return value.replace(
    /\\(?:([\da-f]{1,6})(?:\r\n|[\t\n\f\r ])?|\r\n|[\s\S])/gi,
    (escape, hex?: string) => {
      if (!hex) {
        return /[\r\n\f]/.test(escape) ? "" : escape.slice(1);
      }

      const point = Number.parseInt(hex, 16);

      return point === 0 || point > 0x10ffff || (point >= 0xd800 && point <= 0xdfff)
        ? "\ufffd"
        : String.fromCodePoint(point);
    },
  );
}

/** The address of each `url()` in `css`. */
export function* cssUrls(css: string): Generator<string> {
  for (const { type, value } of cssTokens(css)) {
    if (type === "url") {
      yield address(value);
    }
  }
}

/** Each declaration of a declaration list, with its name and value trimmed. */
export function* cssDeclarations(css: string): Generator<{ name: string; value: string }> {
  let start = 0;
  let colon = -1;
  let depth = 0;

  const read = (end: number) => {
    const name = css.slice(start, colon).trim();
    const value = css.slice(colon + 1, end).trim();

    return colon >= 0 && name && value ? [{ name, value }] : [];
  };

  for (const { type, value, start: at, end } of cssTokens(css)) {
    if (type === "comment" && !css.slice(start, at).trim()) {
      start = end;
    }
    if (type !== "character") {
      continue;
    }

    if (value === "(") {
      depth += 1;
    } else if (value === ")") {
      depth = Math.max(0, depth - 1);
    } else if (depth > 0) {
      continue;
    } else if (value === ":" && colon < 0) {
      colon = at;
    } else if (value === ";") {
      yield* read(at);
      start = at + 1;
      colon = -1;
    }
  }

  yield* read(css.length);
}

const isFontFace = (prelude: string) => prelude.trim().toLowerCase() === "@font-face";

/** Each `@font-face` block of `css`, with the text of the comment before it. */
export function* fontFaceBlocks(css: string): Generator<{ label?: string; body: string }> {
  let label: string | undefined;
  /** The text since the last rule, declaration or `{`. */
  let prelude = "";
  let open = -1;

  for (const { type, value, start, end } of cssTokens(css)) {
    if (open >= 0) {
      if (type === "character" && value === "}") {
        yield { label, body: css.slice(open, start) };
        open = -1;
        prelude = "";
        label = undefined;
      }
    } else if (type === "comment") {
      label = value.trim();
    } else if (type === "character" && value === "{" && isFontFace(prelude)) {
      open = end;
    } else {
      prelude = type === "character" && /[;{}]/.test(value) ? "" : prelude + value;
    }
  }
}
