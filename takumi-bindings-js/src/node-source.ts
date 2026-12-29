import type { Node } from "@takumi-rs/helpers";
import { defaultStylePresets } from "@takumi-rs/helpers/jsx";
import groups from "../../takumi-core/src/html/presets.json";

// The helper table is writable and may have changed before the binding loaded.
const presets = new WeakMap<object, { tag: string; style: object; count: number }>();
for (const [tags, style] of Object.entries(groups)) {
  const count = Object.keys(style).length;
  for (const tag of tags.split(" ")) {
    const preset: unknown = Reflect.get(defaultStylePresets, tag);
    if (preset && typeof preset === "object") {
      presets.set(preset, { tag, style, count });
    }
  }
}

function presetTag(value: object): string | undefined {
  const preset = presets.get(value);
  if (!preset) {
    return undefined;
  }

  let count = 0;
  for (const key in value) {
    if (Object.hasOwn(value, key)) {
      if (
        !Object.hasOwn(preset.style, key) ||
        Reflect.get(value, key) !== Reflect.get(preset.style, key)
      ) {
        return undefined;
      }
      count++;
    }
  }

  return count === preset.count ? preset.tag : undefined;
}

const LONE_SURROGATE = /\p{Cs}/u;

/** The most arrays and objects `serde_json` reads nested inside each other. */
const MAX_DEPTH = 127;

/** The longest string a tree sent as JSON holds. JSON copies a longer one, such as a `data:` URI, more times than the tree. */
const MAX_JSON_STRING = 64 * 1024;

/**
 * JSON text a binding reads in place of a node tree, faster than the tree, and off the main thread in napi.
 *
 * @internal
 */
export type JsonSource = { json: string };

/**
 * A node tree as {@link JsonSource} when JSON keeps every value in it within {@link MAX_DEPTH} and
 * every string within {@link MAX_JSON_STRING}, a copy of the tree's root otherwise, and HTML as is.
 * The copy preserves the root fields if the caller replaces them before rendering finishes.
 * @internal
 */
export function toNativeSource(source: Node | string): Node | string | JsonSource {
  if (typeof source === "string") {
    return source;
  }

  const depths = new WeakMap<object, number>();

  try {
    return {
      json: JSON.stringify(source, function (this: Record<string, unknown>, key, value: unknown) {
        if (this[key] !== value || LONE_SURROGATE.test(key) || !isJsonValue(value)) {
          throw source;
        }

        if (typeof value === "object" && value !== null) {
          if (key === "preset") {
            const tag = presetTag(value);
            if (tag !== undefined) {
              return tag;
            }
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
    return { ...source };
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
