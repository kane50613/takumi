import { describe, expect, it } from "bun:test";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { cssEntryToText, styleTexts } from "./preview-css";

describe("preview css", () => {
  it("rewrites a @theme block to :root", () => {
    expect(cssEntryToText("@theme inline { --color-brand: #f00; }")).toBe(
      ":root { --color-brand: #f00; }",
    );
  });
});

describe("styleTexts", () => {
  it("reads each style element of the markup, with @theme as the rule a browser keeps", () => {
    expect(
      styleTexts(
        '<div><style>@theme { --color-brand: red; }</style><p class="bg-brand">x</p></div>',
      ),
    ).toEqual([":root { --color-brand: red; }"]);
  });

  it("reads style text as React writes it, without unescaping it", () => {
    const markup = renderToStaticMarkup(createElement("style", null, 'a > b { content: "&amp;" }'));

    expect(styleTexts(markup)).toEqual(['a > b { content: "&amp;" }']);
  });
});

describe("styleTexts tag names", () => {
  it("leaves out an element whose name only starts with style", () => {
    expect(
      styleTexts("<style-panel><style>@theme { --color-brand: red; }</style></style-panel>"),
    ).toEqual([":root { --color-brand: red; }"]);
  });
});

describe("styleTexts in scripts", () => {
  it("leaves out a style tag written inside a script", () => {
    const markup = renderToStaticMarkup(
      createElement("script", null, 'const sample = "<style>body { color: red }</style>"'),
    );

    expect(styleTexts(markup)).toEqual([]);
  });
});

describe("styleTexts raw text", () => {
  it("keeps a style whose text names a script tag, ahead of a script", () => {
    const markup = renderToStaticMarkup(
      createElement(
        "div",
        null,
        createElement("style", null, 'p::before { content: "<script>" }'),
        createElement("script", null, "1"),
      ),
    );

    expect(styleTexts(markup)).toEqual(['p::before { content: "<script>" }']);
  });
});

describe("styleTexts offsets", () => {
  it("reads a style after text whose lowercase form is longer", () => {
    const markup = renderToStaticMarkup(
      createElement(
        "div",
        null,
        createElement("p", null, "İİİİ"),
        createElement("style", null, "p { color: red }"),
      ),
    );

    expect(styleTexts(markup)).toEqual(["p { color: red }"]);
  });
});

describe("styleTexts end tags", () => {
  // React escapes `</s` inside script and style text, so the markup here is written by hand.
  it("ends a script only at a complete end tag", () => {
    const markup =
      '<script>const sample = "</scripture><style>body { color: red }</style>";</script>';

    expect(styleTexts(markup)).toEqual([]);
  });
});
