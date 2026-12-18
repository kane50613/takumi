import type { TakumiWarning } from "./types";

/** What went wrong, so a caller can branch on it without reading the message. */
export type TakumiErrorCode =
  /** A render with `strict` gave a warning it names. */
  | "warnings"
  /** A node tree, markup, style sheet, or option that cannot be read, or a value out of range. */
  | "invalid-input"
  /** A font that failed to load or decode where the call needed it. */
  | "font"
  /** An image that failed the render instead of being left out. */
  | "image"
  /** The output that could not be encoded. */
  | "encode"
  /** Anything takumi does not expect to fail. */
  | "internal";

/** The codes a binding throws its errors with. */
type BindingErrorCode = Exclude<TakumiErrorCode, "warnings">;

const bindingErrorCodes: ReadonlySet<string> = new Set<BindingErrorCode>([
  "invalid-input",
  "font",
  "image",
  "encode",
  "internal",
]);

function isBindingErrorCode(code: unknown): code is BindingErrorCode {
  return typeof code === "string" && bindingErrorCodes.has(code);
}

/**
 * Marks a {@link TakumiError} across the copies of this module each takumi package bundles, where
 * `instanceof` would see different classes.
 */
const brand = Symbol.for("takumi.error");

/** An error takumi raises on purpose, with a code to branch on. */
export class TakumiError extends Error {
  readonly code: TakumiErrorCode;
  /** The warnings that failed a `strict` render. */
  readonly warnings?: TakumiWarning[];

  constructor(
    code: TakumiErrorCode,
    message: string,
    options: { cause?: unknown; warnings?: TakumiWarning[] } = {},
  ) {
    super(message, { cause: options.cause });
    this.name = "TakumiError";
    this.code = code;
    this.warnings = options.warnings;
    Object.defineProperty(this, brand, { value: true });
  }
}

/** Whether `value` is a {@link TakumiError} from any takumi package. */
export function isTakumiError(value: unknown): value is TakumiError {
  return typeof value === "object" && value !== null && Reflect.get(value, brand) === true;
}

/** Which warnings fail a render: any for `true`, or those whose code it lists. */
export type StrictOption = boolean | string[];

/**
 * Rejects with a `"warnings"` {@link TakumiError} when `strict` names any of `warnings`.
 *
 * @internal
 */
export function assertStrict(warnings: TakumiWarning[], strict: StrictOption | undefined): void {
  const failing = warnings.filter(
    ({ code }) => strict === true || (Array.isArray(strict) && strict.includes(code)),
  );

  if (failing.length === 0) {
    return;
  }

  throw new TakumiError(
    "warnings",
    `The render gave ${failing.length === 1 ? "a warning" : `${failing.length} warnings`} that strict fails on: ${failing.map(({ message }) => message).join(" ")}`,
    { warnings: failing },
  );
}

/**
 * `error` as a {@link TakumiError} when a binding threw it with a code, and as is otherwise.
 *
 * @internal
 */
export function codedError(error: unknown): unknown {
  if (!(error instanceof Error) || isTakumiError(error)) {
    return error;
  }

  const code: unknown = Reflect.get(error, "code");

  return isBindingErrorCode(code) ? new TakumiError(code, error.message, { cause: error }) : error;
}

/**
 * Runs `call`, throwing what it throws as {@link codedError} gives it.
 *
 * @internal
 */
export function throwingCoded<T>(call: () => T): T {
  try {
    return call();
  } catch (error) {
    throw codedError(error);
  }
}
