// Modified from https://github.com/vercel/satori/blob/2a0878a7f329bdba3a17ad68f71186a47add0dde/src/handler/presets.ts
// Reference from https://chromium.googlesource.com/chromium/blink/+/master/Source/core/css/html.css

import type { CSSProperties, JSX } from "react";

import groups from "../../../takumi-core/src/html/presets.json";

type PresetEntry = { tag: string; style: Record<string, unknown>; count: number };

const PRESET_REGISTRY_KEY = Symbol.for("takumi.defaultStylePresets");
const registryHolder = globalThis as Record<PropertyKey, unknown>;
const presetRegistry: WeakMap<object, PresetEntry> =
  registryHolder[PRESET_REGISTRY_KEY] instanceof WeakMap
    ? (registryHolder[PRESET_REGISTRY_KEY] as WeakMap<object, PresetEntry>)
    : (registryHolder[PRESET_REGISTRY_KEY] = new WeakMap<object, PresetEntry>());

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
