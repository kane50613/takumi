// Modified from https://github.com/vercel/satori/blob/2a0878a7f329bdba3a17ad68f71186a47add0dde/src/handler/presets.ts
// Reference from https://chromium.googlesource.com/chromium/blink/+/master/Source/core/css/html.css

import type { CSSProperties, JSX } from "react";

import groups from "../../takumi-core/src/html/presets.json";

type PresetEntry = { tag: string; style: Record<string, unknown>; count: number };

const presetRegistry = new WeakMap<object, PresetEntry>();

/** @deprecated Override the defaults of an element in a style sheet instead. */
export const defaultStylePresets: Partial<Record<keyof JSX.IntrinsicElements, CSSProperties>> =
  Object.fromEntries(
    Object.entries(groups).flatMap(([tags, style]) => {
      const count = Object.keys(style).length;

      return tags.split(" ").map((tag) => {
        const preset = { ...style };

        presetRegistry.set(preset, { tag, style, count });

        return [tag, preset];
      });
    }),
  );

/** @internal */
export function presetTag(value: object): string | undefined {
  const preset = presetRegistry.get(value);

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
