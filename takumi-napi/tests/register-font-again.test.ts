import { expect, test } from "bun:test";
import { Renderer } from "../index";
import { renderNative } from "./native";

const fontData = await Bun.file("../assets/fonts/geist/Geist[wght].woff2").arrayBuffer();
const options = { width: 240, height: 64, format: "png" as const };
const text = (fontFamily: string) => ({
  tagName: "div",
  style: `font-family: ${fontFamily}; font-size: 32px`,
  children: "Again",
});

test("one font registered under two families draws both in it", async () => {
  const renderer = new Renderer();

  const alpha = await renderer.registerFont({ name: "Alpha", data: fontData });
  const beta = await renderer.registerFont({ name: "Beta", data: new Uint8Array(fontData) });

  expect(alpha.map((family) => family.name)).toEqual(["Alpha"]);
  expect(beta.map((family) => family.name)).toEqual(["Beta"]);

  const [drawnInAlpha, drawnInBeta] = await Promise.all([
    renderNative(renderer, text("Alpha"), options),
    renderNative(renderer, text("Beta"), options),
  ]);

  expect(Buffer.compare(drawnInAlpha.output, drawnInBeta.output)).toBe(0);
});

test("a font registered again after its family is removed loads its bytes again", async () => {
  const renderer = new Renderer();

  await renderer.registerFont({ name: "Alpha", data: fontData });
  const drawn = (await renderNative(renderer, text("Alpha"), options)).output;

  renderer.unregisterFont("Alpha");
  await renderer.registerFont({ name: "Beta", data: fontData });

  expect(Buffer.compare((await renderNative(renderer, text("Beta"), options)).output, drawn)).toBe(
    0,
  );
});
