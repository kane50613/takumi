import { describe, expect, test } from "bun:test";
import { fromJsx } from "../src/jsx";
import type { TextNode } from "../src/types";
import { fromMarkup } from "./markup";

const STYLE = `<style>.box{background:#2c82c9}</style>`;
const BODY = `<div class="box">x</div>`;

describe("markup", () => {
  test("collects <style> from a fragment", () => {
    expect(fromMarkup(`${STYLE}${BODY}`).css).toEqual([".box{background:#2c82c9}"]);
  });

  test("collects <style> from <head> in a full document", () => {
    const { css } = fromMarkup(`<html><head>${STYLE}</head><body>${BODY}</body></html>`);

    expect(css).toEqual([".box{background:#2c82c9}"]);
  });

  test("does not render <head> content as nodes", () => {
    const { node } = fromMarkup(
      `<html><head><title>t</title>${STYLE}</head><body>${BODY}</body></html>`,
    );

    expect(JSON.stringify(node)).not.toContain('"t"');
  });

  test("decodes character references in text nodes", () => {
    const { node } = fromMarkup("<div>a&nbsp;b &deg; &#176; &quot;q&quot;</div>");

    expect((node as TextNode).text).toBe('a\u00a0b ° ° "q"');
  });

  test("keeps an element holding only white space a container", () => {
    for (const html of ["<div> </div>", "<div>&#32;\n</div>"]) {
      expect(fromMarkup(html).node.type).toBe("container");
    }
  });

  test("decodes character references in nested text nodes", () => {
    const { node } = fromMarkup("<div><span>1&lt;2</span><div>&euro;5</div></div>");

    expect(JSON.stringify(node)).toContain("1<2");
    expect(JSON.stringify(node)).toContain("€5");
  });

  test("leaves unknown references untouched", () => {
    const { node } = fromMarkup("<div>&notarealentity; &amp;</div>");

    expect((node as TextNode).text).toBe("&notarealentity; &");
  });

  test("decodes references in image src", () => {
    const { node } = fromMarkup('<img src="/image?href=photo.png&amp;w=200&amp;h=200">');

    expect((node as { src: string }).src).toBe("/image?href=photo.png&w=200&h=200");
  });

  test("does not resolve Object.prototype members as entities", () => {
    const { node } = fromMarkup("<div>&constructor; &hasOwnProperty;</div>");

    expect((node as TextNode).text).toBe("&constructor; &hasOwnProperty;");
  });

  // A template literal leaves whitespace around the markup, which arrives as
  // text siblings. An inline root keeps their line box and pushes the content
  // down the page: kane50613/takumi#1283.
  test("keeps a newline-wrapped element a single root", () => {
    const markup = `<div style="width:100%;height:100%"></div>`;

    expect(fromMarkup(`\n  ${markup}\n`).node).toEqual(fromMarkup(markup).node);
  });

  test("leaves surrogate code point references untouched", () => {
    const { node } = fromMarkup("<div>&#xd800;&#57343;</div>");

    expect((node as TextNode).text).toBe("&#xd800;&#57343;");
  });

  test("decodes an upper-case hex reference", () => {
    const { node } = fromMarkup("<div>&#X41;&#Xa9;&#X2764;</div>");

    expect((node as TextNode).text).toBe("A©❤");
  });

  test("remaps C1 references to their windows-1252 characters", () => {
    const { node } = fromMarkup("<div>&#153;&#x99;&#128;&#x9F;&#x92;</div>");

    expect((node as TextNode).text).toBe("™™€Ÿ’");
  });

  test("leaves C1 code points the table does not name", () => {
    const { node } = fromMarkup("<div>&#x81;</div>");

    expect((node as TextNode).text).toBe("");
  });

  test("decodes a null reference as the replacement character", () => {
    const { node } = fromMarkup("<div>&#0;&#x0;</div>");

    expect((node as TextNode).text).toBe("��");
  });

  test("keeps a data URL intact in an inline style", () => {
    const { node } = fromMarkup(
      `<div style="background-image:url(data:image/png;base64,iVBORw0KGgo=);color:red">x</div>`,
    );

    expect(node.style).toEqual({
      backgroundImage: "url(data:image/png;base64,iVBORw0KGgo=)",
      color: "red",
    });
  });

  test("keeps a quoted semicolon inside a declaration value", () => {
    const { node } = fromMarkup(
      `<div style="font-family:'Foo; Bar', sans-serif;color:red">x</div>`,
    );

    expect(node.style).toEqual({ fontFamily: "'Foo; Bar', sans-serif", color: "red" });
  });

  test("still separates ordinary declarations", () => {
    const { node } = fromMarkup(`<div style="color:red;font-size:12px;">x</div>`);

    expect(node.style).toEqual({ color: "red", fontSize: "12px" });
  });

  test("keeps an escaped semicolon outside quotes", () => {
    const backslash = String.fromCharCode(92);
    const { node } = fromMarkup(`<div style="--value:foo${backslash};bar;color:red">x</div>`);

    expect(node.style).toEqual({ "--value": `foo${backslash};bar`, color: "red" });
  });

  test("keeps a semicolon inside a comment out of the split", () => {
    const { node } = fromMarkup(`<div style="color:red/* ; */;font-size:12px">x</div>`);

    expect(node.style).toEqual({ color: "red/* ; */", fontSize: "12px" });
  });

  test("tolerates an unclosed url() in an inline style", () => {
    const { node } = fromMarkup(`<div style="color:red;background-image:url(">x</div>`);

    expect(node.style).toEqual({ color: "red", backgroundImage: "url(" });
  });
});

describe("fromJsx", () => {
  test("collects <style> from <head>", async () => {
    const { css } = await fromJsx(
      <html>
        <head>
          <style>{".box{background:#2c82c9}"}</style>
        </head>
        <body>
          <div className="box">x</div>
        </body>
      </html>,
    );

    expect(css).toEqual([".box{background:#2c82c9}"]);
  });
});
