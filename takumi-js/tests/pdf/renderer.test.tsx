import { expect, mock, test } from "bun:test";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { native, Renderer } from "./backend";

const bytes = readFileSync(join(import.meta.dir, "../../../assets/fonts/geist/Geist[wght].woff2"));

test("a Renderer writes images, PDFs, and paint trees with the fonts it was built with", async () => {
  const data = mock(() => bytes);

  using renderer = new Renderer({ fonts: [{ name: "Held", data }] });

  // The constructor loads nothing.
  expect(data).not.toHaveBeenCalled();

  const node = <p style={{ fontFamily: "Held" }}>Held</p>;
  const png = await renderer.render(node, { width: 120, height: 40 });
  const pdf = await renderer.renderPdf(node, { viewport: { width: 120, height: 40 } });
  const tree = await renderer.paint(node, { width: 120, height: 40 });

  expect(png.subarray(1, 4)).toEqual(new TextEncoder().encode("PNG"));
  expect(new TextDecoder().decode(pdf.subarray(0, 5))).toBe("%PDF-");
  expect(tree.fonts.map((font) => font.family)).toContain("Held");
  // Beside the native addon, paint trees paint on a WebAssembly renderer of their own.
  expect(data).toHaveBeenCalledTimes(native ? 2 : 1);
});

test("a Renderer's methods stay bound when destructured", async () => {
  using renderer = new Renderer();
  const { renderPdf, measurePdf, paint } = renderer;

  expect(new TextDecoder().decode((await renderPdf("<p>a</p>")).subarray(0, 5))).toBe("%PDF-");
  expect((await measurePdf("<p>a</p>")).width).toBeGreaterThan(0);
  expect((await paint("<p>a</p>")).nodes.length).toBeGreaterThan(0);
});

test("a disposed Renderer rejects PDFs and paint trees", async () => {
  const renderer = new Renderer();

  renderer.dispose();

  await expect(renderer.renderPdf("<p>a</p>")).rejects.toThrow("disposed");
  await expect(renderer.paint("<p>a</p>")).rejects.toThrow("disposed");
});

test("dispose lets a render using the renderer finish", async () => {
  const renderer = new Renderer();
  const input = Promise.withResolvers<string>();
  const options = { width: 48, height: 24 };
  const expected = await renderer.render(<span>ok</span>, options);
  const pending = renderer.render(
    input.promise.then((text) => <span>{text}</span>),
    options,
  );

  renderer.dispose();
  input.resolve("ok");

  expect(await pending).toEqual(expected);
  await expect(renderer.render("later", options)).rejects.toThrow("disposed");
});
