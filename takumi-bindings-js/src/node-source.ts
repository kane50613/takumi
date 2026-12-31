import type { Node } from "@takumi-rs/helpers";
import { type SharedJsonSource as JsonSource, toJsonSource } from "@takumi-rs/helpers/renderer";

export type { JsonSource };

type PresetEntry = { tag: string; style: Record<string, unknown>; count: number };

const PRESET_REGISTRY_KEY = Symbol.for("takumi.defaultStylePresets");

function presetTag(value: object): string | undefined {
  const presets = (globalThis as Record<PropertyKey, unknown>)[PRESET_REGISTRY_KEY];

  if (!(presets instanceof WeakMap)) {
    return undefined;
  }

  const preset = presets.get(value) as PresetEntry | undefined;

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

/** The longest string a tree sent as JSON holds. JSON copies a longer one, such as a `data:` URI, more times than the tree. */
const MAX_JSON_STRING = 64 * 1024;

/**
 * A node tree as {@link JsonSource} when JSON keeps every value and string in it, a copy of the
 * tree's root otherwise, and HTML as is. The copy preserves the root fields if the caller replaces
 * them before rendering finishes.
 *
 * @internal
 */
export function toNativeSource(source: Node | string): Node | string | JsonSource {
  return typeof source === "string"
    ? source
    : (toJsonSource(source, MAX_JSON_STRING, presetTag) ?? { ...source });
}
