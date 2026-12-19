import type { TakumiWarning } from "./types";

/** What went wrong, so a caller can branch on it without reading the message. */
export type TakumiErrorCode =
  /** A render with `strict` gave a warning it names. */
  "warnings";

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
