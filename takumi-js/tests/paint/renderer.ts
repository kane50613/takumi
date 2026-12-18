import type { Cache } from "takumi-js";
import * as entry from "takumi-js/paint";

/** A renderer from `createRenderer`, with `paint` bound to it. */
export type Painter = {
  paint: typeof entry.paint;
  readonly cache: Cache;
  dispose(): void;
  [Symbol.dispose](): void;
};

/** A renderer of its own, whose `paint` paints on it. */
export function createRenderer(options?: entry.RendererOptions): Painter {
  const renderer = entry.createRenderer(options);

  return {
    paint: (node, paintOptions) => entry.paint(node, { ...paintOptions, renderer }),
    cache: renderer.cache,
    dispose: () => renderer.dispose(),
    [Symbol.dispose]: () => renderer.dispose(),
  };
}
