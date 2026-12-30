import type { Node } from "@takumi-rs/helpers";
import { defaultStylePresets } from "@takumi-rs/helpers/jsx";
import { type SharedJsonSource as JsonSource, toJsonSource } from "@takumi-rs/helpers/renderer";
import groups from "../../takumi-core/src/html/presets.json";

export type { JsonSource };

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
