import type { TakumiWarning, WarningOptions } from "@takumi-rs/helpers";
import { type FailedImage, shownUrl, warn } from "@takumi-rs/helpers/renderer";
import { rethrowWasmTrap } from "./wasm-instance";
export type { TakumiWarning, WarningOptions } from "@takumi-rs/helpers";
export { warn };

const shownCharacters = 20;

/** The binding calls this after leaving the render's collection scope. */
export function bindingWarnings(
  onWarning: WarningOptions["onWarning"],
  phase: "needs" | "render",
): {
  reportWarning?: (code: TakumiWarning["code"], message: string) => void;
} {
  if (!onWarning) {
    return {};
  }
  return {
    reportWarning(code, message) {
      if (code === "unresolved-font-family") {
        // A needs pass can still load the family. Only its final coverage says what's missing.
        if (phase === "render") {
          warnFamily(message, onWarning);
        }
      } else {
        warn(onWarning, code, message);
      }
    },
  };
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

/** Reports an option warning on each call with a receiver, or once per process on the console. */
export function warnOption(
  onWarning: WarningOptions["onWarning"],
  option: string,
  code: TakumiWarning["code"],
  message: string,
): void {
  if (!onWarning) {
    if (warnedOptions.has(option)) {
      return;
    }
    warnedOptions.add(option);
  }
  warn(onWarning, code, message);
}

/**
 * Reports unknown options on each call, or once per process when printing to the console.
 *
 * @internal
 */
export function warnUnknownOptions(
  caller: string,
  options: WarningOptions | undefined,
  known: Record<string, true>,
  hints?: Record<string, string>,
): void {
  for (const [name, value] of Object.entries(options ?? {})) {
    const key = `${caller} ${name}`;

    if (
      value === undefined ||
      Object.hasOwn(known, name) ||
      (!options?.onWarning && warnedOptions.has(key))
    ) {
      continue;
    }

    if (!options?.onWarning) {
      warnedOptions.add(key);
    }

    const custom = hints && Object.hasOwn(hints, name) ? hints[name] : undefined;
    const near = custom
      ? undefined
      : Object.keys(known).find((candidate) => isNear(name, candidate));
    const hint = custom ? ` ${custom}` : near ? ` Did you mean \`${near}\`?` : "";

    warn(
      options?.onWarning,
      "unknown-option",
      `ignored the option \`${name}\`, since \`${caller}\` has no option of that name.${hint}`,
    );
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
 * Warns that a font failed to load, adding its source if the error does not already name it.
 *
 * @internal
 */
export function warnFontLoadFailed(
  source: string | undefined,
  error: unknown,
  onWarning?: WarningOptions["onWarning"],
): void {
  rethrowWasmTrap(error);
  const message = messageOf(error);
  const suffix = source ? ` fetching ${source}` : "";
  const reason =
    suffix && message.endsWith(suffix) ? message.slice(0, -suffix.length).trimEnd() : message;
  const label = source && !message.endsWith(`: ${source}`) ? ` ${source}` : "";
  warn(onWarning, "font-load-failed", `Failed to load the font${label}: ${reason}`);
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
  onWarning?: WarningOptions["onWarning"],
): void {
  if (missingCharacters.length > 0) {
    const shown = missingCharacters.slice(0, shownCharacters).join("");
    const more = missingCharacters.length - shownCharacters;
    const rest = more > 0 ? ` or ${more} more characters` : "";
    const them = missingCharacters.length > 1 ? "them" : "it";

    warn(
      onWarning,
      "missing-glyph",
      `No font draws "${shown}"${rest}. Add a font that covers ${them} to \`fonts\`, or return one from \`loadFallbacks\`.`,
    );
  }

  for (const family of unresolvedFamilies) {
    warnFamily(family, onWarning);
  }

  for (const { src, error } of failedImages) {
    warn(
      onWarning,
      "image-load-failed",
      `Failed to load the image ${shownUrl(src)}: ${messageOf(error)}`,
    );
  }
}

function warnFamily(family: string, onWarning: WarningOptions["onWarning"]): void {
  warn(
    onWarning,
    "unresolved-font-family",
    family === "monospace"
      ? 'No font provides the family "monospace". Set `generic: "monospace"` for the CSS keyword or `name: "monospace"` for the quoted family.'
      : `No font provides the family "${family}". Add a font named "${family}" to \`fonts\`, or correct the name.`,
  );
}
