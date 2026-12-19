import type { TakumiWarning } from "./types";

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
 * Where a render's warnings go: `onWarning` when the caller gave one, each warning on its own so a
 * handler that throws cannot fail the render or keep the rest from it, else the logger.
 *
 * @internal
 */
export function reporter(
  onWarning: ((warning: TakumiWarning) => void) | undefined,
): (warnings: TakumiWarning[]) => void {
  if (!onWarning) {
    return emit;
  }

  return (warnings) => {
    for (const warning of warnings) {
      try {
        onWarning(warning);
      } catch {
        // A handler that throws must not fail the render that gave the warning.
      }
    }
  };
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
