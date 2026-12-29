import { deepStrictEqual, ok } from "node:assert/strict";
import type { Node } from "@takumi-rs/helpers";
import { Renderer, type TakumiWarning } from "../src/export";

const renderer = new Renderer();
const size = { width: 12, height: 12 };
function source(tag: string): Node {
  return {
    type: "container",
    tw: "class-" + tag,
    children: [{ type: "image", src: "image-" + tag }],
  };
}
function movie(tag: string, onWarning?: (warning: TakumiWarning) => void) {
  const node = source(tag);
  return renderer.renderAnimation({
    ...size,
    fps: 40,
    format: "gif",
    onWarning,
    scenes: Array.from({ length: 40 }, () => ({ node, durationMs: 25 })),
  });
}

for (let round = 0; round < 12; round++) {
  const captured: TakumiWarning[] = [];
  const tag = "captured-" + round;
  await Promise.all([
    movie(tag, (warning) => captured.push(warning)),
    renderer.render(source("still-" + round), size),
    movie("movie-" + round),
  ]);
  deepStrictEqual(
    captured.map((warning) => warning.code),
    ["unknown-utility", "missing-image"],
  );
  ok(captured.every((warning) => warning.message.includes(tag)));
}
await new Promise((resolve) => setImmediate(resolve));
