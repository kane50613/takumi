/** What went wrong, so a caller can branch on it without reading the message. */
export type TakumiErrorCode =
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

const bindingErrorCodes: ReadonlySet<string> = new Set<TakumiErrorCode>([
  "invalid-input",
  "font",
  "image",
  "encode",
  "internal",
]);

function isBindingErrorCode(code: unknown): code is TakumiErrorCode {
  return typeof code === "string" && bindingErrorCodes.has(code);
}

/** Marks a {@link TakumiError} across the copies of this module each takumi package bundles. */
const brand = Symbol.for("takumi.error");

/** An error takumi raises on purpose, with a code to branch on. */
export class TakumiError extends Error {
  /** Matches a {@link TakumiError} from any takumi package, since each bundles its own copy of this class. */
  static override [Symbol.hasInstance](value: unknown): value is TakumiError {
    return typeof value === "object" && value !== null && Reflect.get(value, brand) === true;
  }

  readonly code: TakumiErrorCode;

  constructor(code: TakumiErrorCode, message: string, options: { cause?: unknown } = {}) {
    super(message, { cause: options.cause });
    this.name = "TakumiError";
    this.code = code;
    Object.defineProperty(this, brand, { value: true });
  }
}

/**
 * `error` as a {@link TakumiError} when a binding threw it with a code, and as is otherwise.
 *
 * @internal
 */
export function codedError(error: unknown): unknown {
  if (!(error instanceof Error) || error instanceof TakumiError) {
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
