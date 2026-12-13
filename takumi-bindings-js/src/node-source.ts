import type { DocumentSource } from "./document";

const LONE_SURROGATE = /\p{Cs}/u;

/** The most arrays and objects `serde_json` reads nested inside each other. */
const MAX_DEPTH = 127;

/** The longest string a tree sent as JSON holds. JSON copies a longer one, such as a `data:` URI, more times than the tree. */
const MAX_JSON_STRING = 64 * 1024;

/**
 * JSON text a binding reads in place of an element tree, faster than the tree, and off the main
 * thread in napi.
 *
 * @internal
 */
export type JsonSource = { json: string };

/**
 * An element tree as {@link JsonSource} when JSON keeps every value in it within
 * {@link MAX_DEPTH} and every string within {@link MAX_JSON_STRING}, a copy of the tree's root
 * otherwise, and HTML as is. The copy gives each read its own object, which a wasm renderer's
 * source cache keys on.
 * @internal
 */
export function toNativeSource(source: DocumentSource): DocumentSource | JsonSource {
  if (typeof source === "string") {
    return source;
  }

  // A number is its text and nullish or a boolean is nothing, as children are, which a binding
  // reads from a list.
  if (typeof source === "number" || typeof source === "bigint") {
    return [String(source)];
  }

  if (typeof source !== "object" || source === null) {
    return [];
  }

  const depths = new WeakMap<object, number>();

  try {
    return {
      json: JSON.stringify(source, function (this: Record<string, unknown>, key, value: unknown) {
        if (this[key] !== value || LONE_SURROGATE.test(key) || !isJsonValue(value)) {
          throw source;
        }

        if (typeof value === "object" && value !== null) {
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
    return Array.isArray(source) ? [...source] : { ...source };
  }
}

/** Whether JSON keeps `value` as the native side reads it from an object. */
function isJsonValue(value: unknown): boolean {
  switch (typeof value) {
    case "string":
      return value.length <= MAX_JSON_STRING && !LONE_SURROGATE.test(value);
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
