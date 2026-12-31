import type { Node } from "@takumi-rs/helpers";
import {
  type SharedJsonSource as JsonSource,
  presetTag,
  toJsonSource,
} from "@takumi-rs/helpers/renderer";

export type { JsonSource };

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
