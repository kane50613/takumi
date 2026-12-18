import { describe, expect, test } from "bun:test";
import { container } from "@takumi-rs/bindings-js/nodes";
import { Renderer } from "../bundlers/node";

const node = container({ style: { width: "100%", height: "100%", backgroundColor: "red" } });

describe("numeric options", () => {
  const renderer = new Renderer();

  test("rounds a fractional width and height", async () => {
    const image = await renderer.render(node, { width: 33.5, height: 20.4, format: "raw" });

    expect(image.length).toBe(34 * 20 * 4);
  });

  test("renders at a fractional timeMs", async () => {
    const image = await renderer.render(node, {
      width: 8,
      height: 8,
      format: "raw",
      timeMs: 33.33,
    });

    expect(image.length).toBe(8 * 8 * 4);
  });

  test("clamps a quality above 100", async () => {
    const image = await renderer.render(node, {
      width: 8,
      height: 8,
      format: "jpeg",
      quality: 500,
    });

    expect(image.length).toBeGreaterThan(0);
  });

  test("renders an animation with a fractional durationMs and fps", async () => {
    const animation = await renderer.renderAnimation({
      scenes: [{ node, durationMs: 100.4 }],
      width: 8,
      height: 8,
      fps: 9.6,
      format: "webp",
    });

    expect(animation.length).toBeGreaterThan(0);
  });

  test("names the option a negative width breaks", async () => {
    expect(() => renderer.render(node, { width: -1, height: 8 })).toThrow(
      "`width` must be a number from 0 to 4294967295, got -1",
    );
  });
});
