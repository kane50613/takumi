/** @jsxImportSource hono/jsx */
import { describe, expect, test } from "bun:test";
import { html } from "hono/html";
import { createContext, useContext } from "hono/jsx";
import { Suspense } from "hono/jsx/streaming";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { fromJsx, type FromJsxOptions } from "../../src/jsx";

const later = <T,>(value: T) => new Promise<T>((resolve) => setTimeout(() => resolve(value), 1));

const Loaded = async () => <p>{await later("loaded")}</p>;

describe("hono trees", () => {
  test("render components with their styles as the HTML Hono writes", async () => {
    const Label = ({ text }: { text: string }) => <p style={{ color: "red" }}>{text}</p>;

    expect(
      await fromJsx(
        <div class="card">
          <Label text="hi" />
        </div>,
      ),
    ).toEqual([{ html: '<div class="card"><p style="color:red">hi</p></div>' }]);
  });

  test("read the value a context provider gives", async () => {
    const Theme = createContext("light");
    const Label = () => <p>{useContext(Theme)}</p>;

    expect(
      await fromJsx(
        <div>
          <Theme.Provider value="dark">
            <Label />
          </Theme.Provider>
        </div>,
      ),
    ).toEqual([{ html: "<div><p>dark</p></div>" }]);
  });

  test("draw a Suspense boundary's children, not its fallback", async () => {
    expect(
      await fromJsx(
        <div>
          <Suspense fallback={<p>loading</p>}>
            <Loaded />
          </Suspense>
        </div>,
      ),
    ).toEqual([{ html: "<div><p>loaded</p></div>" }]);
  });

  test("parse an html template with its escaped values", async () => {
    const [child] = await fromJsx(
      html`<div>
        <p>${"x<y"}</p>
        <p>${later("awaited")}</p>
      </div>`,
    );

    // The formatter may reflow the template, so only the white space between tags may differ.
    const markup = typeof child === "object" && "html" in child ? child.html : undefined;

    expect(markup?.replace(/>\s+</g, "><")).toBe("<div><p>x&lt;y</p><p>awaited</p></div>");
  });

  test("parse an html template a React element holds", async () => {
    expect(await fromJsx(createElement("div", null, html`<p>hi</p>`))).toEqual([
      { tagName: "div", attributes: {}, children: [{ html: "<p>hi</p>" }] },
    ]);
  });

  test("keep the attributes of markup Hono renders as React DOM writes them", async () => {
    const options: FromJsxOptions = { tailwindClassesProperty: "tw" };

    expect(await fromJsx(html`<h1 tw="p-4">hi</h1>`, options)).toEqual([
      { html: renderToStaticMarkup(createElement("h1", { tw: "p-4" }, "hi")) },
    ]);
  });

  test("keep a style element in an html template", async () => {
    const markup = html`<style>
        p {
          color: red;
        }
      </style>
      <p>a</p>`;

    expect(await fromJsx(markup)).toEqual([{ html: String(markup) }]);
    expect(String(markup)).toStartWith("<style>");
  });
});

test("a hono element is not an element tree, even one whose tag an element tree uses", async () => {
  expect(await fromJsx(<image href="a.png" />)).toEqual([{ html: '<image href="a.png"></image>' }]);
});
