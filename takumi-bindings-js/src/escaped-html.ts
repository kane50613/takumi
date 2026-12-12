/**
 * A Hono JSX element, or the markup Hono's `html` template and components such as `Suspense`
 * return, typed by shape so a caller needs no `hono` types.
 * <https://github.com/honojs/hono/blob/main/src/utils/html.ts>
 */
export interface EscapedHtml {
  isEscaped: true;
  callbacks?: EscapedHtmlCallback[];
  toString(): string | Promise<string | EscapedHtml>;
}

/** Hono's `HtmlEscapedCallback`, called at the stringify phase. */
type EscapedHtmlCallback = (options: {
  phase: typeof STRINGIFY;
  buffer?: [string];
  context: object;
}) => Promise<string> | undefined;

/** Hono's `HtmlEscapedCallbackPhase.Stringify`. */
const STRINGIFY = 1;

export function isEscapedHtml(value: unknown): value is EscapedHtml {
  return (
    typeof value === "object" && value !== null && "isEscaped" in value && value.isEscaped === true
  );
}

/** A value a {@link html} template interpolates: text is escaped, and markup or a list joins as is. */
export type HtmlValue = EscapedHtml | string | number | boolean | null | undefined | HtmlValue[];

const ESCAPES: Record<string, string> = {
  "&": "&amp;",
  "<": "&lt;",
  ">": "&gt;",
  '"': "&quot;",
  "'": "&#39;",
};

/** The parts of the markup interpolating `value` adds, and the callbacks its nested markup carries. */
function interpolate(
  value: HtmlValue,
  parts: (string | Promise<string | EscapedHtml>)[],
  callbacks: EscapedHtmlCallback[],
): void {
  if (value === null || value === undefined || typeof value === "boolean") {
    return;
  }

  if (Array.isArray(value)) {
    for (const item of value) {
      interpolate(item, parts, callbacks);
    }

    return;
  }

  if (isEscapedHtml(value)) {
    // Hono's `html` carries nested markup's callbacks up, so they run on the whole document.
    callbacks.push(...(value.callbacks ?? []));
    parts.push(value.toString());

    return;
  }

  parts.push(String(value).replace(/[&<>"']/g, (char) => ESCAPES[char] ?? char));
}

/**
 * HTML markup with each interpolated value escaped, as Hono's `html` template escapes it, so text
 * from a request cannot add elements. Pass the result to `render` as you would an HTML string.
 * Nested markup that resolves later, such as Hono's `Suspense`, keeps resolving when `render` reads
 * the result. <https://hono.dev/docs/helpers/html>
 */
export function html(strings: TemplateStringsArray, ...values: HtmlValue[]): EscapedHtml {
  const parts: (string | Promise<string | EscapedHtml>)[] = [strings[0] ?? ""];
  const callbacks: EscapedHtmlCallback[] = [];

  for (const [index, value] of values.entries()) {
    interpolate(value, parts, callbacks);
    parts.push(strings[index + 1] ?? "");
  }

  const markup = (text: string, carried: EscapedHtmlCallback[]): EscapedHtml =>
    Object.assign(new String(text), {
      isEscaped: true as const,
      ...(carried.length > 0 ? { callbacks: carried } : {}),
    });

  if (parts.every((part) => typeof part === "string")) {
    return markup(parts.join(""), callbacks);
  }

  // Hono's `html` resolves to markup that still carries the callbacks, which run once it resolves.
  return {
    isEscaped: true,
    toString: async () => {
      const resolved = await Promise.all(parts);
      const carried = [
        ...callbacks,
        ...resolved.flatMap((part) => (isEscapedHtml(part) ? (part.callbacks ?? []) : [])),
      ];

      return markup(resolved.join(""), carried);
    },
  };
}

/**
 * The markup `c.html()` sends for `html`, rendered and resolved by Hono, so context, `Suspense`,
 * and `ErrorBoundary` behave as Hono defines them.
 * <https://github.com/honojs/hono/blob/main/src/utils/html.ts>
 */
export function resolveEscapedHtml(html: EscapedHtml): Promise<string> {
  return resolve(html, {});
}

async function resolve(value: unknown, context: object, buffer?: [string]): Promise<string> {
  const html: unknown = await (typeof value === "object" &&
  value !== null &&
  !(value instanceof String) &&
  !(value instanceof Promise)
    ? value.toString()
    : value);
  const callbacks = isEscapedHtml(html) ? html.callbacks : undefined;

  if (!callbacks?.length) {
    return String(html);
  }

  if (buffer) {
    buffer[0] += String(html);
  } else {
    buffer = [String(html)];
  }

  const results = await Promise.all(
    callbacks.map((callback) => callback({ phase: STRINGIFY, buffer, context })),
  );

  await Promise.all(results.filter(Boolean).map((result) => resolve(result, context, buffer)));

  return buffer[0];
}
