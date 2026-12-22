import { afterAll, expect, test } from "bun:test";
import { Renderer } from "../bundlers/node";

const renderer = new Renderer();

afterAll(() => {
  renderer.free();
});

const draw = (text: string) =>
  renderer.renderSvg(`<div style="font-size: 32px">${text}</div>`, { width: 200, height: 60 });

test("draws canonically equivalent text alike", async () => {
  const composed = await draw("\u00C5 K \u00E9");

  // The Angstrom and Kelvin signs, which decompose to the letters the font has.
  expect(await draw("\u212B \u212A \u00E9")).toBe(composed);
  expect(await draw("A\u030A K e\u0301")).toBe(composed);
});
