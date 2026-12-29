import type { Renderer } from "../../src/backend/renderer";

export type Backend = "native" | "wasm";

type Document = {
  html: string;
  size: { width: number; height: number; format: "png" | "webp" | "jpeg" };
};

async function rendererClass(backend: Backend) {
  if (backend === "native") {
    return (await import("@takumi-rs/core")).Renderer;
  }
  return (await import("@takumi-rs/wasm/node")).Renderer;
}

/** A renderer whose cache fills up early in the run. */
export async function rendererFactory(backend: Backend): Promise<() => Renderer> {
  const Renderer = await rendererClass(backend);
  return () => new Renderer({ cache: { maxBytes: 8 * 1024 * 1024 } });
}

/** Spreads `value` over 32 bits, the same way in every run. */
export function mix(value: number): number {
  let bits = Math.imul(value ^ (value >>> 16), 0x45d9f3b);
  bits = Math.imul(bits ^ (bits >>> 16), 0x45d9f3b);
  return (bits ^ (bits >>> 16)) >>> 0;
}

const formats = ["png", "webp", "jpeg"] as const;

/** A document no other seed gives, so that every cache takes in new entries. */
export function documentOf(seed: number): Document {
  const bits = mix(seed);
  const color = (bits & 0xffffff).toString(16).padStart(6, "0");
  const rows = Array.from(
    { length: bits % 9 },
    (_, row) => `<tr><td>Row ${row}</td><td>${bits ^ row}</td></tr>`,
  ).join("");
  const picture = btoa(
    `<svg xmlns="http://www.w3.org/2000/svg" width="40" height="40"><rect width="${bits % 40}" height="30" fill="#${color}"/></svg>`,
  );

  return {
    html: `<style>.c${seed}{color:#${color};font-size:${12 + (bits % 30)}px;filter:blur(${bits % 3}px);--v${seed}:${bits}px}</style>
<div tw="flex flex-col p-${bits % 8} gap-2 bg-[#${color}]">
<div class="c${seed}">Report ${seed}</div>
<img src="data:image/svg+xml;base64,${picture}">
<table>${rows}</table>
</div>`,
    size: {
      width: 120 + (mix(seed + 1) % 4) * 90,
      height: 120 + (mix(seed + 2) % 4) * 60,
      format: formats[mix(seed + 3) % formats.length] ?? "png",
    },
  };
}
