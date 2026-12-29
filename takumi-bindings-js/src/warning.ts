import { type FailedImage, shownUrl } from "@takumi-rs/helpers/renderer";

const shownCharacters = 20;

/** Prints `message` with `console.warn` in the form takumi's Rust warnings take. */
function warn(message: string): void {
  console.warn(`takumi: ${message}`);
}

/** Whether `a` is `b` but for letter case or one typo, a swap of two neighbors included. */
function isNear(a: string, b: string): boolean {
  const from = a.toLowerCase();
  const to = b.toLowerCase();
  let at = 0;

  while (at < from.length && from[at] === to[at]) {
    at++;
  }

  const rest = from.slice(at + 1);
  const other = to.slice(at + 1);

  return (
    from === to ||
    rest === other ||
    rest === to.slice(at) ||
    from.slice(at) === other ||
    (from[at] === to[at + 1] && from[at + 1] === to[at] && from.slice(at + 2) === to.slice(at + 2))
  );
}

const warnedOptions = new Set<string>();

/**
 * Warns once per process for each option of `options` that `caller` has no option of the name of,
 * `known` holding the names it has.
 *
 * @internal
 */
export function warnUnknownOptions(
  caller: string,
  options: object | undefined,
  known: Record<string, true>,
): void {
  for (const [name, value] of Object.entries(options ?? {})) {
    const key = `${caller} ${name}`;

    if (value === undefined || Object.hasOwn(known, name) || warnedOptions.has(key)) {
      continue;
    }

    warnedOptions.add(key);

    const near = Object.keys(known).find((candidate) => isNear(name, candidate));
    const hint = near ? ` Did you mean \`${near}\`?` : "";

    warn(`ignored the option \`${name}\`, since \`${caller}\` has no option of that name.${hint}`);
  }
}

/** The message of `cause`, which can be any thrown value. */
function messageOf(cause: unknown): string {
  if (cause instanceof Error) {
    return cause.message;
  }

  try {
    return String(cause);
  } catch {
    return "a value that has no text form";
  }
}

/**
 * Warns that the font `source` names, the URL of an `@font-face` file or of a font listed by URL and
 * otherwise the key the renderer keeps the font under, failed to load with `error`.
 *
 * @internal
 */
export function warnFontLoadFailed(source: string, error: unknown): void {
  warn(`Failed to load the font ${shownUrl(source)}: ${messageOf(error)}`);
}

/**
 * Warns about what a render found no font for, and about the images that failed to load.
 *
 * @internal
 */
export function warnUndrawn(
  missingCharacters: string[],
  unresolvedFamilies: string[],
  failedImages: FailedImage[],
): void {
  if (missingCharacters.length > 0) {
    const shown = missingCharacters.slice(0, shownCharacters).join("");
    const more = missingCharacters.length - shownCharacters;
    const rest = more > 0 ? ` or ${more} more characters` : "";
    const them = missingCharacters.length > 1 ? "them" : "it";

    warn(
      `No font draws "${shown}"${rest}. Add a font that covers ${them} to \`fonts\`, or return one from \`loadFallbacks\`.`,
    );
  }

  for (const family of unresolvedFamilies) {
    if (family === "monospace") {
      warn(
        'No font provides the family "monospace". Set `generic: "monospace"` for the CSS keyword or `name: "monospace"` for the quoted family.',
      );
      continue;
    }
    warn(
      `No font provides the family "${family}". Add a font named "${family}" to \`fonts\`, or correct the name.`,
    );
  }

  for (const { src, error } of failedImages) {
    warn(`Failed to load the image ${shownUrl(src)}: ${messageOf(error)}`);
  }
}
