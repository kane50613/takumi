import { describe, expect, it } from "bun:test";
import { cssEntryToText, treeStyleTexts } from "./preview-css";

describe("preview css", () => {
  it("rewrites a @theme block to :root", () => {
    expect(cssEntryToText("@theme inline { --color-brand: #f00; }")).toBe(
      ":root { --color-brand: #f00; }",
    );
  });
});

describe("treeStyleTexts", () => {
  it("reads each style element of a tree, with @theme as the rule a browser keeps", () => {
    expect(
      treeStyleTexts([
        {
          tag: "div",
          attrs: {},
          children: [
            { tag: "style", attrs: {}, children: ["@theme { --color-brand: red; }"] },
            { tag: "p", attrs: { class: "bg-brand" }, children: ["x"] },
          ],
        },
      ]),
    ).toEqual([":root { --color-brand: red; }"]);
  });

  it("reads style elements inside markup children", () => {
    expect(
      treeStyleTexts([{ html: "<style>@theme { --color-brand: red; }</style><p>x</p>" }]),
    ).toEqual([":root { --color-brand: red; }"]);
  });
});
