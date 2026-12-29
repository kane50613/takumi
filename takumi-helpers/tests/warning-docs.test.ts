import { expect, test } from "bun:test";

const root = new URL("../../", import.meta.url);

test("the render reference lists each public warning code", async () => {
  const source = await Bun.file(new URL("takumi-helpers/src/warning.ts", root)).text();
  const reference = await Bun.file(new URL("docs/content/docs/reference/render.mdx", root)).text();
  const codes = Array.from(source.matchAll(/\| "([a-z-]+)"/g), (match) => match[1]);
  expect(codes).toContain("missing-image");
  for (const code of codes) {
    expect(reference).toContain(`| \`${code}\``);
  }
});

test("release examples use public functions from the diagnostics module", async () => {
  const source = await Bun.file(new URL("takumi-core/src/diagnostics.rs", root)).text();
  const notes = new Bun.Glob(".tegami/*.md");
  for await (const path of notes.scan(root.pathname)) {
    const note = await Bun.file(new URL(path, root)).text();
    for (const [, name] of note.matchAll(/diagnostics::([a-z_]\w*)\(/g)) {
      expect(source, path).toMatch(new RegExp(`^pub fn ${name}\\b`, "m"));
    }
  }
});
