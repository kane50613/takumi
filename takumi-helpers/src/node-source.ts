import type { Node } from "./types";

const LONE_SURROGATE = /\p{Cs}/u;

/** The most arrays and objects `serde_json` reads nested inside each other. */
const MAX_DEPTH = 127;

/**
 * JSON text a binding reads in place of a node tree, faster than the tree, and off the main thread in napi.
 *
 * @internal
 */
export type JsonSource = { json: string };

/**
 * `source` as {@link JsonSource}, or `undefined` when JSON would change a value in it, nests deeper
 * than {@link MAX_DEPTH}, or holds a string longer than `maxString`. `presetTag` names the element
 * whose preset style a `preset` equals, which then goes in place of the style.
 *
 * @internal
 */
export function toJsonSource(
  source: Node,
  maxString: number = Infinity,
  presetTag?: (preset: object) => string | undefined,
): JsonSource | undefined {
  const depths = new WeakMap<object, number>();

  try {
    return {
      json: JSON.stringify(source, function (this: Record<string, unknown>, key, value: unknown) {
        if (this[key] !== value || LONE_SURROGATE.test(key) || !isJsonValue(value, maxString)) {
          throw source;
        }

        if (typeof value === "object" && value !== null) {
          const tag = key === "preset" ? presetTag?.(value) : undefined;

          if (tag !== undefined) {
            return tag;
          }

          const depth = (depths.get(this) ?? 0) + 1;

          if (depth > MAX_DEPTH) {
            throw source;
          }

          depths.set(value, depth);
        }

        return value ?? null;
      }),
    };
  } catch {
    return undefined;
  }
}

/**
 * A node tree as {@link JsonSource} when JSON keeps every value in it within {@link MAX_DEPTH}, the
 * tree itself otherwise, and HTML as is.
 *
 * @internal
 * @deprecated Will be removed in v3.
 */
export function toNativeSource(source: Node | string): Node | string | JsonSource {
  return typeof source === "string" ? source : (toJsonSource(source) ?? source);
}

/** Whether JSON keeps `value` as the native side reads it from an object. */
function isJsonValue(value: unknown, maxString: number): boolean {
  switch (typeof value) {
    case "string":
      return value.length <= maxString && !LONE_SURROGATE.test(value);
    case "number":
      return Number.isFinite(value);
    case "boolean":
    case "undefined":
      return true;
    case "object":
      return (
        value === null ||
        Array.isArray(value) ||
        [Object.prototype, null].includes(Object.getPrototypeOf(value))
      );
    default:
      return false;
  }
}
