// Modified from https://github.com/vercel/satori/blob/2a0878a7f329bdba3a17ad68f71186a47add0dde/src/handler/presets.ts
// Reference from https://chromium.googlesource.com/chromium/blink/+/master/Source/core/css/html.css

import type { CSSProperties, JSX } from "react";

import groups from "../../../takumi-core/src/html/presets.json";

export const defaultStylePresets: Partial<Record<keyof JSX.IntrinsicElements, CSSProperties>> =
  Object.fromEntries(
    Object.entries(groups).flatMap(([tags, style]) =>
      tags.split(" ").map((tag) => [tag, { ...style }]),
    ),
  );
