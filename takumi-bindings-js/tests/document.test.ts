import { describe, expect, test } from "bun:test";
import { createElement } from "react";
import { resolveDocument, sheetsOf } from "../src/document";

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

test("sheetsOf lists one sheet or many", () => {
  expect(sheetsOf("a {}")).toEqual(["a {}"]);
  expect(sheetsOf(["a {}", "b {}"])).toEqual(["a {}", "b {}"]);
  expect(sheetsOf([])).toBeUndefined();
  expect(sheetsOf(undefined)).toBeUndefined();
});
