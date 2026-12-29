/** A diagnostic from a single render. */
export type TakumiWarning = {
  code:
    | "unknown-utility"
    | "missing-image"
    | "unsupported-css"
    | "invalid-css"
    | "unresolved-font-family"
    | "image-decode-failed"
    | "unknown-option"
    | "deprecated-option"
    | "font-load-failed"
    | "image-load-failed"
    | "missing-glyph"
    | "backend-fallback";
  message: string;
};

export type WarningOptions = {
  /** Receives this call's warnings instead of console.warn. Exceptions are ignored. */
  onWarning?: (warning: TakumiWarning) => void;
};

export function warn(
  onWarning: WarningOptions["onWarning"],
  code: TakumiWarning["code"],
  message: string,
): void {
  if (!onWarning) {
    console.warn(`takumi: ${message}`);
    return;
  }

  try {
    const result: unknown = onWarning({ code, message });
    if (result !== null && typeof result === "object") {
      void Promise.resolve(result).catch(() => {});
    }
  } catch {
    // Reporting a warning must not change the render's result.
  }
}
