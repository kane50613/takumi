import { expect, mock, test } from "bun:test";
import { readFileSync } from "node:fs";
import { Renderer } from "../bundlers/node";

const loads: string[] = [];
const chunk = readFileSync(new URL("../pkg/takumi_wasm_font.wasm", import.meta.url));

mock.module("@takumi-rs/wasm/chunks/font", () => {
  loads.push("font");

  return { default: chunk };
});

const jakarta = readFileSync(
  new URL(
    "../../assets/fonts/plus-jakarta-sans/PlusJakartaSans-VariableFont_wght.woff2",
    import.meta.url,
  ),
);
const options = { width: 200, height: 60 } as const;
const text = { tagName: "p", style: "font-size: 24px", children: "Hello" };

test("a render whose fonts draw its text never loads the default font", async () => {
  using renderer = new Renderer();

  await renderer.registerFont({ name: "Jakarta", data: jakarta });
  expect(
    await renderer.render({ ...text, style: "font-size: 24px; font-family: Jakarta" }, options),
  ).toBeInstanceOf(Uint8Array);
  await renderer.measure({ tagName: "div", style: "width: 10px; height: 10px" }, options);
  expect(loads).toEqual([]);
});

test("a render with text no font draws loads the default font once", async () => {
  using renderer = new Renderer();
  const first = await renderer.render(text, { ...options, report: true });

  expect(loads).toEqual(["font"]);
  expect(first.warnings).toEqual([]);

  const second = await renderer.render(text, options);

  expect(loads).toEqual(["font"]);
  expect(second).toEqual(first.output);
});

const geist = readFileSync(
  new URL("../../assets/fonts/geist/geist-latin-wght-300-800.ttf", import.meta.url),
);

test("the default font draws as the same font registered under its name does", async () => {
  using renderer = new Renderer();
  using registered = new Renderer();

  await registered.registerFont({ name: "Geist", data: geist });

  expect(await renderer.render(text, options)).toEqual(await registered.render(text, options));
});

test("a family named Geist draws the default font beside registered fonts", async () => {
  using renderer = new Renderer();
  using registered = new Renderer();
  const named = { ...text, style: "font-size: 24px; font-family: Geist" };

  await renderer.registerFont({ name: "Jakarta", data: jakarta });
  await registered.registerFont({ name: "Jakarta", data: jakarta });
  await registered.registerFont({ name: "Geist", data: geist });

  const { output, warnings } = await renderer.render(named, { ...options, report: true });

  expect(warnings).toEqual([]);
  expect(output).toEqual(await registered.render(named, options));
});
