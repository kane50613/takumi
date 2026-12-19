import { describe, expect, test } from "bun:test";
import { createElement } from "react";
import { resolveDocument } from "../src/document";
import { lazy, sheetsOf } from "../src/wasm-renderer";

describe("resolveDocument", () => {
  test("keeps HTML and element trees as they are", async () => {
    const tree = { tagName: "p", children: "a" };

    expect(await resolveDocument("<p>a</p>")).toBe("<p>a</p>");
    expect(await resolveDocument(tree)).toBe(tree);
  });

  test("renders JSX whose element type a node tree also uses", async () => {
    const element = createElement("image", { href: "a.png" });

    expect(await resolveDocument(element)).toEqual([
      { tagName: "image", attributes: { href: "a.png" }, children: [] },
    ]);
  });
});

test("sheetsOf puts the option's sheets before the document's", () => {
  expect(sheetsOf("a {}", ["b {}"])).toEqual(["a {}", "b {}"]);
  expect(sheetsOf(["a {}"], [])).toEqual(["a {}"]);
  expect(sheetsOf(undefined, [])).toBeUndefined();
});

test("lazy creates its value once", () => {
  let made = 0;
  const value = lazy(() => ++made);

  expect([value(), value()]).toEqual([1, 1]);
});
