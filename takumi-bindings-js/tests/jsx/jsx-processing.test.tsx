import { describe, expect, spyOn, test } from "bun:test";
import { User2 } from "lucide-react";
import { createElement, type ReactNode } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { Bitmap, fromJsx, type JsxChild, type JsxElement } from "../../src/jsx";
import { resolveDocument } from "../../src/document";
import { toNativeSource } from "../../src/node-source";
import { fromV2Node } from "../../src/nodes";

/** Props a test writes as JSON, since React's types know only the props its elements take. */
function propsOf(json: string): Record<string, unknown> {
  return JSON.parse(json);
}

function elementOf(tree: JsxChild[]): JsxElement {
  const [child] = tree;

  if (typeof child !== "object" || !("tagName" in child)) {
    throw new Error("Expected an element");
  }

  return child;
}

/** The `selected` flags of the options in `children`, in order. */
function selectedFlags(children: JsxChild[]): boolean[] {
  return children.flatMap((child) => {
    if (typeof child === "string" || !("tagName" in child)) {
      return [];
    }

    return child.tagName === "option"
      ? [Boolean(child.attributes.selected)]
      : selectedFlags(child.children);
  });
}

describe("fromJsx", () => {
  test("renders an element as its tag with the text as a child", async () => {
    expect(await fromJsx(createElement("div", null, "Hello World"))).toEqual([
      { tagName: "div", attributes: {}, children: ["Hello World"] },
    ]);
  });

  test("rejects a plain object as a JSX child, as React does", async () => {
    await expect(fromJsx({ type: "div", props: { children: "Hello World" } })).rejects.toThrow(
      "Objects are not valid as a JSX child",
    );
    await expect(fromJsx(createElement("div", null, JSON.parse('{"text":"x"}')))).rejects.toThrow(
      "Objects are not valid as a JSX child",
    );
  });

  test("leaves out an empty or null style", async () => {
    for (const style of [{}, null]) {
      const element = elementOf(await fromJsx(createElement("div", { style }, "x")));

      expect(element.style).toBeUndefined();
    }
  });

  test("leaves the default style of a tag to the renderer", async () => {
    expect(await fromJsx(<h1>Hello</h1>)).toEqual([
      { tagName: "h1", attributes: {}, children: ["Hello"] },
    ]);
    expect(elementOf(await fromJsx(<pre>Hello</pre>)).style).toBeUndefined();
  });

  test("converts text to a string child", async () => {
    expect(await fromJsx("Hello World")).toEqual(["Hello World"]);
  });

  test("converts a number to its text", async () => {
    expect(await fromJsx(42)).toEqual(["42"]);
  });

  test("returns nothing for null, undefined, and false", async () => {
    expect(await fromJsx(null)).toEqual([]);
    expect(await fromJsx(undefined)).toEqual([]);
    expect(await fromJsx(false)).toEqual([]);
  });

  test("keeps the text of an element holding only white space", async () => {
    expect(await fromJsx(<div> </div>)).toEqual([
      { tagName: "div", attributes: {}, children: [" "] },
    ]);
  });

  test("passes id and className to text elements", async () => {
    expect(
      await fromJsx(
        <p id="headline" className="text-xl">
          Hello
        </p>,
      ),
    ).toEqual([
      { tagName: "p", attributes: { id: "headline", class: "text-xl" }, children: ["Hello"] },
    ]);
  });

  test("passes id and className to container elements", async () => {
    expect(
      await fromJsx(
        <div id="wrapper" className="stack">
          <span>First</span>
          <span>Second</span>
        </div>,
      ),
    ).toEqual([
      {
        tagName: "div",
        attributes: { id: "wrapper", class: "stack" },
        children: [
          { tagName: "span", attributes: {}, children: ["First"] },
          { tagName: "span", attributes: {}, children: ["Second"] },
        ],
      },
    ]);
  });

  test("supports class prop as alias for className", async () => {
    expect(
      await fromJsx(
        createElement("div", propsOf('{"id":"wrapper","class":"stack"}'), <span>First</span>),
      ),
    ).toEqual([
      {
        tagName: "div",
        attributes: { id: "wrapper", class: "stack" },
        children: [{ tagName: "span", attributes: {}, children: ["First"] }],
      },
    ]);
  });

  test("className takes precedence over class", async () => {
    const props = propsOf('{"className":"from-className","class":"from-class"}');

    expect(await fromJsx(createElement("div", props, <span>Content</span>))).toEqual([
      {
        tagName: "div",
        attributes: { class: "from-className" },
        children: [{ tagName: "span", attributes: {}, children: ["Content"] }],
      },
    ]);
  });

  test("handles function components", async () => {
    const MyComponent = ({ name }: { name: string }) => <div>Hello {name}</div>;

    expect(await fromJsx(<MyComponent name="World" />)).toEqual([
      { tagName: "div", attributes: {}, children: ["Hello ", "World"] },
    ]);
  });

  test("writes a style object as React DOM does", async () => {
    expect(
      await fromJsx(
        <p
          style={{
            WebkitTextStroke: "1px red",
            width: 10,
            opacity: 0.5,
            marginTop: 0,
            lineHeight: 1.5,
            backgroundColor: "red",
          }}
        >
          Hello
        </p>,
      ),
    ).toEqual([
      {
        tagName: "p",
        attributes: {},
        style:
          "-webkit-text-stroke:1px red;width:10px;opacity:0.5;margin-top:0;line-height:1.5;background-color:red",
        children: ["Hello"],
      },
    ]);
  });

  test("handles async function components", async () => {
    const AsyncComponent = async ({ name }: { name: string }) => <div>Hello {name}</div>;

    expect(await fromJsx(<AsyncComponent name="Async" />)).toEqual([
      { tagName: "div", attributes: {}, children: ["Hello ", "Async"] },
    ]);
  });

  test("handles fragments", async () => {
    expect(
      await fromJsx(
        <>
          <div>First</div>
          <div>Second</div>
        </>,
      ),
    ).toEqual([
      { tagName: "div", attributes: {}, children: ["First"] },
      { tagName: "div", attributes: {}, children: ["Second"] },
    ]);
  });

  test("handles arrays", async () => {
    const items = ["First", "Second", "Third"];

    expect(
      await fromJsx(
        <div>
          {items.map((item) => (
            <span key={item}>{item}</span>
          ))}
        </div>,
      ),
    ).toEqual([
      {
        tagName: "div",
        attributes: {},
        children: items.map((item) => ({ tagName: "span", attributes: {}, children: [item] })),
      },
    ]);
  });

  test("flattens nested array children", async () => {
    expect(await fromJsx(<p>{["Hello", [" World"]]}</p>)).toEqual([
      { tagName: "p", attributes: {}, children: ["Hello", " World"] },
    ]);
  });

  test("leaves out null children in iterables", async () => {
    expect(await fromJsx(<p>{["Hello", null]}</p>)).toEqual([
      { tagName: "p", attributes: {}, children: ["Hello"] },
    ]);
  });

  test("keeps img elements with their attributes", async () => {
    expect(await fromJsx(<img src="https://example.com/image.jpg" alt="Test" />)).toEqual([
      {
        tagName: "img",
        attributes: { src: "https://example.com/image.jpg", alt: "Test" },
        children: [],
      },
    ]);
  });

  test("passes id and className to img elements", async () => {
    expect(
      await fromJsx(
        <img src="https://example.com/image.jpg" id="hero-image" className="rounded" alt="Test" />,
      ),
    ).toEqual([
      {
        tagName: "img",
        attributes: {
          src: "https://example.com/image.jpg",
          id: "hero-image",
          class: "rounded",
          alt: "Test",
        },
        children: [],
      },
    ]);
  });

  test("keeps the width and height of an img", async () => {
    expect(
      await fromJsx(
        <img src="https://example.com/image.jpg" width={100} height={100} alt="Test" />,
      ),
    ).toEqual([
      {
        tagName: "img",
        attributes: { src: "https://example.com/image.jpg", width: 100, height: 100, alt: "Test" },
        children: [],
      },
    ]);
  });

  test("keeps a width or height in other units than pixels as written", async () => {
    expect(
      await fromJsx(
        <div>
          <svg width="100%" height="2em" viewBox="0 0 2 1" />
          <svg width="24px" height={12} />
          <img src="https://example.com/image.jpg" width="50%" height="" />
        </div>,
      ),
    ).toEqual([
      {
        tagName: "div",
        attributes: {},
        children: [
          {
            tagName: "svg",
            attributes: { width: "100%", height: "2em", viewBox: "0 0 2 1" },
            children: [],
          },
          { tagName: "svg", attributes: { width: "24px", height: 12 }, children: [] },
          {
            tagName: "img",
            attributes: { src: "https://example.com/image.jpg", width: "50%", height: "" },
            children: [],
          },
        ],
      },
    ]);
  });

  test("maps default tw property to the tw attribute", async () => {
    expect(await fromJsx(<p tw="text-red-500">Hello</p>)).toEqual([
      { tagName: "p", attributes: { tw: "text-red-500" }, children: ["Hello"] },
    ]);
  });

  test("maps configured tailwind classes property to the tw attribute", async () => {
    const props = propsOf('{"classes":"text-red-500"}');

    expect(
      await fromJsx(createElement("p", props, "Hello"), { tailwindClassesProperty: "classes" }),
    ).toEqual([{ tagName: "p", attributes: { tw: "text-red-500" }, children: ["Hello"] }]);
  });

  test("keeps an img without src for the renderer to reject", async () => {
    expect(await fromJsx(<img alt="No src" />)).toEqual([
      { tagName: "img", attributes: { alt: "No src" }, children: [] },
    ]);
  });

  test("handles external lucide-react icon as svg elements", async () => {
    const svg = elementOf(await fromJsx(<User2 />));

    expect(svg).toMatchObject({
      tagName: "svg",
      attributes: { viewBox: "0 0 24 24", "stroke-width": 2 },
      children: [
        { tagName: "circle", attributes: { cx: "12", cy: "8", r: "5" }, children: [] },
        { tagName: "path", children: [] },
      ],
    });
  });

  test("keeps a quoted fontFeatureSettings value beside an icon and text", async () => {
    const div = elementOf(
      await fromJsx(
        <div style={{ fontFeatureSettings: "'ss01' on" }}>
          <User2 />
          Hello
        </div>,
      ),
    );

    expect(div.style).toBe("font-feature-settings:'ss01' on");
    expect(div.children).toEqual([expect.objectContaining({ tagName: "svg" }), "Hello"]);
  });

  test("handles deeply nested structures", async () => {
    expect(
      await fromJsx(
        <div>
          <h1>Title</h1>
          <div>
            <p>
              Paragraph with <strong>bold</strong> text
            </p>
            <ul>
              <li>Item 1</li>
              <li>Item 2</li>
            </ul>
          </div>
        </div>,
      ),
    ).toEqual([
      {
        tagName: "div",
        attributes: {},
        children: [
          { tagName: "h1", attributes: {}, children: ["Title"] },
          {
            tagName: "div",
            attributes: {},
            children: [
              {
                tagName: "p",
                attributes: {},
                children: [
                  "Paragraph with ",
                  { tagName: "strong", attributes: {}, children: ["bold"] },
                  " text",
                ],
              },
              {
                tagName: "ul",
                attributes: {},
                children: [
                  { tagName: "li", attributes: {}, children: ["Item 1"] },
                  { tagName: "li", attributes: {}, children: ["Item 2"] },
                ],
              },
            ],
          },
        ],
      },
    ]);
  });

  test("handles promises", async () => {
    expect(await fromJsx(Promise.resolve("Resolved text"))).toEqual(["Resolved text"]);
  });

  test("builds complex JSX with an image", async () => {
    expect(
      await fromJsx(
        <div>
          <h1>Welcome</h1>
          <div>
            <span>Item 1</span>
            <span>Item 2</span>
          </div>
          <img src="https://example.com/logo.png" alt="Logo" />
        </div>,
      ),
    ).toEqual([
      {
        tagName: "div",
        attributes: {},
        children: [
          { tagName: "h1", attributes: {}, children: ["Welcome"] },
          {
            tagName: "div",
            attributes: {},
            children: [
              { tagName: "span", attributes: {}, children: ["Item 1"] },
              { tagName: "span", attributes: {}, children: ["Item 2"] },
            ],
          },
          {
            tagName: "img",
            attributes: { src: "https://example.com/logo.png", alt: "Logo" },
            children: [],
          },
        ],
      },
    ]);
  });

  test("handles svg elements as elements of the tree", async () => {
    const component = (
      <svg
        width="60"
        height="60"
        viewBox="0 0 180 180"
        filter="url(#logo-shadow)"
        xmlns="http://www.w3.org/2000/svg"
      >
        <title>Logo</title>
        <circle cx="90" cy="90" r="86" fill="url(#logo-iconGradient)" />
        <defs>
          <filter id="logo-shadow" colorInterpolationFilters="sRGB">
            <feDropShadow dx="0" dy="0" stdDeviation="4" floodColor="white" floodOpacity="1" />
          </filter>
          <linearGradient id="logo-iconGradient" gradientTransform="rotate(45)">
            <stop offset="45%" stopColor="black" />
            <stop offset="100%" stopColor="white" />
          </linearGradient>
        </defs>
      </svg>
    );

    expect(await fromJsx(component)).toEqual([
      {
        tagName: "svg",
        attributes: {
          width: "60",
          height: "60",
          viewBox: "0 0 180 180",
          filter: "url(#logo-shadow)",
          xmlns: "http://www.w3.org/2000/svg",
        },
        children: [
          { tagName: "title", attributes: {}, children: ["Logo"] },
          {
            tagName: "circle",
            attributes: { cx: "90", cy: "90", r: "86", fill: "url(#logo-iconGradient)" },
            children: [],
          },
          {
            tagName: "defs",
            attributes: {},
            children: [
              {
                tagName: "filter",
                attributes: { id: "logo-shadow", "color-interpolation-filters": "sRGB" },
                children: [
                  {
                    tagName: "feDropShadow",
                    attributes: {
                      dx: "0",
                      dy: "0",
                      stdDeviation: "4",
                      "flood-color": "white",
                      "flood-opacity": "1",
                    },
                    children: [],
                  },
                ],
              },
              {
                tagName: "linearGradient",
                attributes: { id: "logo-iconGradient", gradientTransform: "rotate(45)" },
                children: [
                  {
                    tagName: "stop",
                    attributes: { offset: "45%", "stop-color": "black" },
                    children: [],
                  },
                  {
                    tagName: "stop",
                    attributes: { offset: "100%", "stop-color": "white" },
                    children: [],
                  },
                ],
              },
            ],
          },
        ],
      },
    ]);
  });

  test("passes id and className to svg elements", async () => {
    expect(
      await fromJsx(
        <svg id="logo" className="icon" width="10" height="12" xmlns="http://www.w3.org/2000/svg">
          <rect width="10" height="12" />
        </svg>,
      ),
    ).toEqual([
      {
        tagName: "svg",
        attributes: {
          id: "logo",
          class: "icon",
          width: "10",
          height: "12",
          xmlns: "http://www.w3.org/2000/svg",
        },
        children: [{ tagName: "rect", attributes: { width: "10", height: "12" }, children: [] }],
      },
    ]);
  });

  test("passes id and className to br elements", async () => {
    expect(await fromJsx(<br id="line-break" className="spacer" />)).toEqual([
      { tagName: "br", attributes: { id: "line-break", class: "spacer" }, children: [] },
    ]);
  });

  test("collects JSX attributes into element attributes", async () => {
    expect(
      await fromJsx(
        <button type="button" data-kind="hero" aria-label="Promo" draggable hidden={false}>
          <img src="https://example.com/a.png" alt="Preview" draggable />
        </button>,
      ),
    ).toEqual([
      {
        tagName: "button",
        attributes: {
          type: "button",
          "data-kind": "hero",
          "aria-label": "Promo",
          draggable: "true",
          hidden: false,
        },
        children: [
          {
            tagName: "img",
            attributes: { src: "https://example.com/a.png", alt: "Preview", draggable: "true" },
            children: [],
          },
        ],
      },
    ]);
  });

  test("writes boolean props as React DOM does", async () => {
    const element = (
      <label
        htmlFor="name"
        data-on={false}
        aria-hidden
        draggable={false}
        spellCheck
        contentEditable={false}
        hidden={false}
        inert
      >
        a
      </label>
    );

    expect(renderToStaticMarkup(element)).toBe(
      '<label for="name" data-on="false" aria-hidden="true" draggable="false" spellCheck="true" contentEditable="false" inert="">a</label>',
    );
    expect(await fromJsx(element)).toEqual([
      {
        tagName: "label",
        attributes: {
          for: "name",
          "data-on": "false",
          "aria-hidden": "true",
          draggable: "false",
          spellCheck: "true",
          contentEditable: "false",
          hidden: false,
          inert: true,
        },
        children: ["a"],
      },
    ]);
  });

  test("renames props as React DOM does", async () => {
    const form = <form acceptCharset="utf-8" />;
    const meta = <meta httpEquiv="refresh" />;

    expect(renderToStaticMarkup(form)).toBe('<form accept-charset="utf-8"></form>');
    expect(renderToStaticMarkup(meta)).toBe('<meta http-equiv="refresh"/>');
    expect(elementOf(await fromJsx(form)).attributes).toEqual({ "accept-charset": "utf-8" });
    expect(elementOf(await fromJsx(meta)).attributes).toEqual({ "http-equiv": "refresh" });
  });

  test("keeps a number id and lang for the renderer to write as text", async () => {
    const props = propsOf('{"id":5,"lang":5}');

    expect(elementOf(await fromJsx(createElement("div", props, "a"))).attributes).toEqual({
      id: 5,
      lang: 5,
    });
  });

  test("keeps style elements in the tree", async () => {
    expect(
      await fromJsx(
        <div>
          <style>{".box { color: red; }"}</style>
          <span>Hello</span>
        </div>,
      ),
    ).toEqual([
      {
        tagName: "div",
        attributes: {},
        children: [
          { tagName: "style", attributes: {}, children: [".box { color: red; }"] },
          { tagName: "span", attributes: {}, children: ["Hello"] },
        ],
      },
    ]);
  });

  test("keeps style elements from fragments in order", async () => {
    const Wrapper = ({ children }: { children: ReactNode }) => <>{children}</>;

    expect(
      await fromJsx(
        <div>
          <Wrapper>
            <style>{".a { color: red; }"}</style>
          </Wrapper>
          <style>{".b { color: blue; }"}</style>
          <span>Content</span>
        </div>,
      ),
    ).toEqual([
      {
        tagName: "div",
        attributes: {},
        children: [
          { tagName: "style", attributes: {}, children: [".a { color: red; }"] },
          { tagName: "style", attributes: {}, children: [".b { color: blue; }"] },
          { tagName: "span", attributes: {}, children: ["Content"] },
        ],
      },
    ]);
  });

  test("keeps a style element in head", async () => {
    expect(
      await fromJsx(
        <html>
          <head>
            <style>{".box{background:#2c82c9}"}</style>
          </head>
          <body>
            <div className="box">x</div>
          </body>
        </html>,
      ),
    ).toEqual([
      {
        tagName: "html",
        attributes: {},
        children: [
          {
            tagName: "head",
            attributes: {},
            children: [
              { tagName: "style", attributes: {}, children: [".box{background:#2c82c9}"] },
            ],
          },
          {
            tagName: "body",
            attributes: {},
            children: [{ tagName: "div", attributes: { class: "box" }, children: ["x"] }],
          },
        ],
      },
    ]);
  });

  test("leaves out boolean children of a style element", async () => {
    expect(
      await fromJsx(
        <style>
          {"body{"}
          {true}
          {"color:red;}"}
        </style>,
      ),
    ).toEqual([{ tagName: "style", attributes: {}, children: ["body{", "color:red;}"] }]);
  });

  test("passes the html dir attribute on text elements", async () => {
    expect(await fromJsx(<div dir="rtl">Hello</div>)).toEqual([
      { tagName: "div", attributes: { dir: "rtl" }, children: ["Hello"] },
    ]);
  });

  test("passes the html dir attribute on container elements", async () => {
    expect(
      await fromJsx(
        <div dir="ltr">
          <span>Content</span>
        </div>,
      ),
    ).toEqual([
      {
        tagName: "div",
        attributes: { dir: "ltr" },
        children: [{ tagName: "span", attributes: {}, children: ["Content"] }],
      },
    ]);
  });

  test("passes a dir other than ltr or rtl as it is", async () => {
    expect(await fromJsx(<div dir="auto">Hello</div>)).toEqual([
      { tagName: "div", attributes: { dir: "auto" }, children: ["Hello"] },
    ]);
  });

  test("passes the html dir attribute on img elements", async () => {
    expect(await fromJsx(<img src="https://example.com/a.png" dir="rtl" alt="test" />)).toEqual([
      {
        tagName: "img",
        attributes: { src: "https://example.com/a.png", dir: "rtl", alt: "test" },
        children: [],
      },
    ]);
  });
});

describe("select", () => {
  test("marks the options its value selects as React DOM does", async () => {
    const error = spyOn(console, "error").mockImplementation(() => {});

    for (const element of [
      <select value="b" onChange={() => {}}>
        <option value="a">A</option>
        <option value="b">B</option>
      </select>,
      <select defaultValue="B">
        <option>A</option>
        <option selected>{"B"}</option>
      </select>,
      <select defaultValue="B">
        <option>{new Set(["B"])}</option>
      </select>,
      <select multiple defaultValue={["a", "c"]}>
        <optgroup label="g">
          <option value="a">A</option>
          <option value="b">B</option>
        </optgroup>
        <option value="c">C</option>
      </select>,
      <div>
        <option selected>A</option>
        <option selected={false}>B</option>
      </div>,
    ]) {
      const markup = renderToStaticMarkup(element);
      const expected = [...markup.matchAll(/<option\b[^>]*>/g)].map((option) =>
        option[0].includes('selected=""'),
      );

      expect(selectedFlags(await fromJsx(element))).toEqual(expected);
    }

    error.mockRestore();
  });
});

describe("element trees takumi emits", () => {
  test("render as JSX again, so fromJsx output can be rendered", async () => {
    const tree = await fromJsx(
      <div>
        <p>a</p>
      </div>,
    );

    expect(await resolveDocument(tree)).toEqual(tree);
  });

  test("write an object prop as the string React DOM writes", async () => {
    expect(await fromJsx(<div data-tags={["a", "b"]} />)).toEqual([
      { tagName: "div", attributes: { "data-tags": "a,b" }, style: undefined, children: [] },
    ]);
  });

  test("keep image data to an img src, writing any other src as text", async () => {
    const props: Record<string, unknown> = { src: { value: "x" } };

    expect(await fromJsx(<div {...props} />)).toEqual([
      { tagName: "div", attributes: { src: "[object Object]" }, style: undefined, children: [] },
    ]);
  });

  test("keep image data on an IMG written in any case", async () => {
    const rgba = { width: 1, height: 1, data: new Uint8Array(4) };

    expect(await fromJsx(createElement("IMG", { src: rgba }))).toMatchObject([
      { tagName: "IMG", attributes: { src: rgba } },
    ]);
  });

  test("keep a quoted style value an escaped CRLF continues", async () => {
    const fontFamily = '"A\\\r\nB"';

    expect(await fromJsx(<p style={{ fontFamily }} />)).toMatchObject([
      { tagName: "p", style: `font-family:${fontFamily}` },
    ]);
  });

  test("give a Bitmap the configured Tailwind prop", async () => {
    const rgba = { width: 1, height: 1, data: new Uint8Array(4) };
    const props: Record<string, unknown> = { classes: "w-full" };
    const [img] = await fromJsx(<Bitmap {...rgba} {...props} />, {
      tailwindClassesProperty: "classes",
    });

    expect(img).toMatchObject({ tagName: "img", attributes: { tw: "w-full", src: rgba } });
  });
});

describe("toNativeSource", () => {
  test("reads a primitive root as the children it stands for", () => {
    expect(toNativeSource(42)).toEqual(["42"]);
    expect(toNativeSource(null)).toEqual([]);
    expect(toNativeSource(false)).toEqual([]);
  });
});

describe("fromV2Node", () => {
  test("keeps the attribute dimensions of an image without numeric ones", () => {
    expect(
      fromV2Node({ type: "image", src: "a.png", tagName: "img", attributes: { width: "32" } }),
    ).toMatchObject({ tagName: "img", attributes: { src: "a.png", width: "32" } });
  });
});
