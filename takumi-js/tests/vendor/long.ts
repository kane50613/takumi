import { mock } from "bun:test";
import { type Recording, replay } from "./replay";
import { render, renderAnimation, type RenderInput, type RenderOptions } from "../../src/render";

const calls: Recording[] = await Bun.file(
  (process.env.TMPDIR ?? "/tmp") + "/recordings.json",
).json();
const path = "../long-use/documents";
const { documentOf, mix, rendererFactory } = await import(path);

// Feed the known-picture checks and the stream of new documents in the same test.
mock.module(path, () => ({
  mix,
  rendererFactory,
  documentOf(seed: number) {
    const call = calls[seed < calls.length ? seed : Math.floor(seed / 5) % calls.length];
    return call && (seed < calls.length || seed % 5 === 0)
      ? { html: call, size: {} }
      : documentOf(seed);
  },
}));
mock.module("../../src", () => ({
  renderAnimation,
  render(input: RenderInput | Recording, options: RenderOptions) {
    if (input && typeof input === "object" && "pdf" in input) {
      return replay(input, input.pdf ? undefined : options);
    }
    return render(input, options);
  },
}));
