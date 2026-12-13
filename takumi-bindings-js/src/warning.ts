import type { FailedImage } from "./fetch/images";
import type { TakumiWarning } from "./types";

const shownCharacters = 20;

/** How much the logger reports: `"warn"` and below print, and `"silent"` prints nothing. */
export type LogLevel = "debug" | "info" | "warn" | "error" | "silent";

/** A warning the logger hands its handler. */
export type LogEntry = {
  level: "warn";
  warning: TakumiWarning;
  message: string;
};

/** Where takumi's warnings go when no caller asked for them. */
export type LoggerOptions = {
  /** The least severe entry to report. @default "warn" */
  level?: LogLevel;
  /** Receives each entry in place of the console. Passing `undefined` puts the console back. */
  handler?: (entry: LogEntry) => void;
};

type LoggerState = { level: LogLevel; handler?: (entry: LogEntry) => void };

/**
 * Shared through the global object, since each takumi package bundles its own copy of this module
 * and one `configure` call has to reach them all.
 */
const stateKey = Symbol.for("takumi.logger");

function isLoggerState(value: unknown): value is LoggerState {
  return typeof value === "object" && value !== null && "level" in value;
}

function loggerState(): LoggerState {
  const shared: unknown = Reflect.get(globalThis, stateKey);

  if (isLoggerState(shared)) {
    return shared;
  }

  const state: LoggerState = { level: "warn" };

  Reflect.set(globalThis, stateKey, state);

  return state;
}

/** Where takumi prints the warnings no caller asked to receive. */
export const logger: {
  /** Changes the level, or hands every entry to `handler` instead of the console. */
  configure(options: LoggerOptions): void;
} = {
  configure(options: LoggerOptions): void {
    const state = loggerState();

    if (options.level !== undefined) {
      state.level = options.level;
    }

    if ("handler" in options) {
      state.handler = options.handler;
    }
  },
};

/** Hands `warning` to the logger, printing it with `console.warn` unless a handler takes it. */
function warn(warning: TakumiWarning): void {
  const { level, handler } = loggerState();

  if (level === "error" || level === "silent") {
    return;
  }

  try {
    if (handler) {
      handler({ level: "warn", warning, message: warning.message });
    } else {
      console.warn(`takumi: ${warning.message}`);
    }
  } catch {
    // A handler or `console.warn` that throws must not fail the render that gave the warning.
  }
}

/**
 * The message of `cause`, which can be any thrown value.
 *
 * @internal
 */
export function messageOf(cause: unknown): string {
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
 * The warning that the font `source` names, the URL of an `@font-face` file or of a font listed by
 * URL and otherwise the key the renderer keeps the font under, failed to load with `error`.
 *
 * @internal
 */
export function fontLoadFailed(source: string, error: unknown): TakumiWarning {
  return {
    code: "font-load-failed",
    message: `Failed to load the font ${source}: ${messageOf(error)}`,
  };
}

/**
 * The warnings about what a render found no font for, and about the images that failed to load.
 *
 * @internal
 */
export function undrawn(
  missingCharacters: string[],
  unresolvedFamilies: string[],
  failedImages: FailedImage[],
): TakumiWarning[] {
  const warnings: TakumiWarning[] = [];

  if (missingCharacters.length > 0) {
    const shown = missingCharacters.slice(0, shownCharacters).join("");
    const more = missingCharacters.length - shownCharacters;
    const rest = more > 0 ? ` or ${more} more characters` : "";
    const them = missingCharacters.length > 1 ? "them" : "it";

    warnings.push({
      code: "missing-glyph",
      message: `No font draws "${shown}"${rest}. Add a font that covers ${them} to \`fonts\`, or return one from \`loadFallbacks\`.`,
    });
  }

  for (const family of unresolvedFamilies) {
    warnings.push({
      code: "unresolved-font-family",
      message: `No font provides the family "${family}". Add a font named "${family}" to \`fonts\`, or correct the name.`,
    });
  }

  for (const { src, error } of failedImages) {
    warnings.push({
      code: "image-load-failed",
      message: `Failed to load the image ${src}: ${messageOf(error)}`,
    });
  }

  return warnings;
}

/**
 * The warnings a binding call gave that the render reports. An unresolved family is left out, since
 * {@link undrawn} names it from what the render needs.
 *
 * @internal
 */
export function fromBinding(warnings: TakumiWarning[]): TakumiWarning[] {
  return warnings.filter(({ code }) => code !== "unresolved-font-family");
}

/**
 * Hands a render's warnings to the logger.
 *
 * @internal
 */
export function emit(warnings: TakumiWarning[]): void {
  for (const warning of warnings) {
    warn(warning);
  }
}
