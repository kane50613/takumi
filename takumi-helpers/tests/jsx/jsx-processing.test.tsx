import { describe, expect, spyOn, test } from "bun:test";
import { User2 } from "lucide-react";
import type { ReactNode } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { container } from "../../src/helpers";
import { fromHtml } from "../../src/html";
import { fromJsx } from "../../src/jsx";
import { defaultStylePresets } from "../../src/jsx/style-presets";
import type { ContainerNode, ImageNode, TextNode } from "../../src/types";

describe("fromJsx", () => {
  test("handles React like object", async () => {
    const { node } = await fromJsx({
      type: "div",
      props: {
        children: "Hello World",
      },
    });

    expect(node).toEqual({
      type: "text",
      text: "Hello World",
      preset: defaultStylePresets.div,
      tagName: "div",
    } satisfies TextNode);
  });

  test("leaves out an empty or null style", async () => {
    for (const style of [{}, null]) {
      const { node } = await fromJsx({ type: "div", props: { style, children: "x" } });

      expect(node).not.toHaveProperty("style");
    }
  });

  test("converts text to TextNode", async () => {
    const { node } = await fromJsx("Hello World");
    expect(node).toEqual({
      type: "text",
      text: "Hello World",
      preset: defaultStylePresets.span,
    } satisfies TextNode);
  });

  test("converts number to TextNode", async () => {
    const { node } = await fromJsx(42);
    expect(node).toEqual({
      type: "text",
      text: "42",
      preset: defaultStylePresets.span,
    } satisfies TextNode);
  });

  test("returns empty container for null/undefined/false", async () => {
    {
      const { node } = await fromJsx(null);
      expect(node).toEqual({
        type: "container",
      } satisfies ContainerNode);
    }
    {
      const { node } = await fromJsx(undefined);
      expect(node).toEqual({
        type: "container",
      } satisfies ContainerNode);
    }
    {
      const { node } = await fromJsx(false);
      expect(node).toEqual({
        type: "container",
      } satisfies ContainerNode);
    }
  });

  test("folds a div holding only text into a TextNode", async () => {
    const { node } = await fromJsx(<div>Hello</div>);
    expect(node).toEqual({
      type: "text",
      text: "Hello",
      preset: defaultStylePresets.div,
      tagName: "div",
    } satisfies TextNode);
  });

  test("keeps an element holding only white space a container", async () => {
    const { node } = await fromJsx(<div> </div>);

    expect(node.type).toBe("container");
  });

  test("passes tagName, id, className to text nodes", async () => {
    const { node } = await fromJsx(
      <p id="headline" className="text-xl">
        Hello
      </p>,
    );

    expect(node).toEqual({
      type: "text",
      text: "Hello",
      preset: defaultStylePresets.p,
      tagName: "p",
      id: "headline",
      className: "text-xl",
    } satisfies TextNode);
  });

  test("passes tagName, id, className to container nodes", async () => {
    const { node } = await fromJsx(
      <div id="wrapper" className="stack">
        <span>First</span>
        <span>Second</span>
      </div>,
    );

    expect(node).toEqual({
      type: "container",
      children: [
        {
          type: "text",
          text: "First",
          preset: defaultStylePresets.span,
          tagName: "span",
        },
        {
          type: "text",
          text: "Second",
          preset: defaultStylePresets.span,
          tagName: "span",
        },
      ],
      preset: defaultStylePresets.div,
      tagName: "div",
      id: "wrapper",
      className: "stack",
    } satisfies ContainerNode);
  });

  test("supports class prop as alias for className on container nodes", async () => {
    const { node } = await fromJsx(
      // @ts-expect-error: used to test class prop as alias for className
      <div id="wrapper" class="stack">
        <span>First</span>
        <span>Second</span>
      </div>,
    );

    expect(node).toEqual({
      type: "container",
      children: [
        {
          type: "text",
          text: "First",
          preset: defaultStylePresets.span,
          tagName: "span",
        },
        {
          type: "text",
          text: "Second",
          preset: defaultStylePresets.span,
          tagName: "span",
        },
      ],
      preset: defaultStylePresets.div,
      tagName: "div",
      id: "wrapper",
      className: "stack",
    } satisfies ContainerNode);
  });

  test("className takes precedence over class on container nodes", async () => {
    const { node } = await fromJsx(
      // @ts-expect-error: used to test class prop as alias for className
      <div className="from-className" class="from-class">
        <span>Content</span>
      </div>,
    );

    expect(node).toEqual({
      type: "container",
      children: [
        {
          type: "text",
          text: "Content",
          preset: defaultStylePresets.span,
          tagName: "span",
        },
      ],
      preset: defaultStylePresets.div,
      tagName: "div",
      className: "from-className",
    } satisfies ContainerNode);
  });
  test("handles function components", async () => {
    const MyComponent = ({ name }: { name: string }) => <div>Hello {name}</div>;

    const { node } = await fromJsx(<MyComponent name="World" />);
    expect(node).toEqual({
      type: "text",
      text: "Hello World",
      preset: defaultStylePresets.div,
      tagName: "div",
    } satisfies TextNode);
  });

  test("handles style casing correctly", async () => {
    const { node } = await fromJsx(
      <p
        style={{
          WebkitTextStroke: "1px red",
        }}
      >
        Hello
      </p>,
    );

    expect(node).toEqual({
      type: "text",
      text: "Hello",
      preset: {
        marginTop: "1em",
        marginBottom: "1em",
        display: "block",
      },
      style: {
        WebkitTextStroke: "1px red",
      },
      tagName: "p",
    } satisfies TextNode);
  });

  test("handles async function components", async () => {
    const AsyncComponent = async ({ name }: { name: string }) => <div>Hello {name}</div>;

    const { node } = await fromJsx(<AsyncComponent name="Async" />);
    expect(node).toEqual({
      type: "text",
      text: "Hello Async",
      preset: defaultStylePresets.div,
      tagName: "div",
    } satisfies TextNode);
  });

  test("handles fragments", async () => {
    const { node } = await fromJsx(
      <>
        <div>First</div>
        <div>Second</div>
      </>,
    );

    expect(node).toEqual({
      type: "container",
      children: [
        {
          type: "text",
          text: "First",
          tagName: "div",
          preset: defaultStylePresets.div,
        },
        {
          type: "text",
          text: "Second",
          tagName: "div",
          preset: defaultStylePresets.div,
        },
      ],
      style: {
        display: "block",
        width: "100%",
        height: "100%",
      },
    } satisfies ContainerNode);
  });

  test("handles arrays", async () => {
    const items = ["First", "Second", "Third"];
    const { node } = await fromJsx(
      <div>
        {items.map((item) => (
          <span key={item}>{item}</span>
        ))}
      </div>,
    );

    expect(node).toEqual({
      type: "container",
      children: [
        {
          type: "text",
          text: "First",
          preset: defaultStylePresets.span,
          tagName: "span",
        },
        {
          type: "text",
          text: "Second",
          preset: defaultStylePresets.span,
          tagName: "span",
        },
        {
          type: "text",
          text: "Third",
          preset: defaultStylePresets.span,
          tagName: "span",
        },
      ],
      preset: defaultStylePresets.div,
      tagName: "div",
    } satisfies ContainerNode);
  });

  test("treats nested array children as non-pure text", async () => {
    const { node } = await fromJsx({
      type: "p",
      props: {
        children: ["Hello", [" World"]],
      },
    });

    expect(node).toEqual({
      type: "container",
      preset: defaultStylePresets.p,
      tagName: "p",
      children: [
        {
          type: "text",
          text: "Hello",
          preset: defaultStylePresets.span,
        },
        {
          type: "text",
          text: " World",
          preset: defaultStylePresets.span,
        },
      ],
    } satisfies ContainerNode);
  });

  test("treats null children in iterables as non-pure text", async () => {
    const { node } = await fromJsx({
      type: "p",
      props: {
        children: ["Hello", null],
      },
    });

    expect(node).toEqual({
      type: "container",
      preset: defaultStylePresets.p,
      tagName: "p",
      children: [
        {
          type: "text",
          text: "Hello",
          preset: defaultStylePresets.span,
        },
      ],
    } satisfies ContainerNode);
  });

  test("converts img elements to ImageNode", async () => {
    const { node } = await fromJsx(<img src="https://example.com/image.jpg" alt="Test" />);
    expect(node).toEqual({
      type: "image",
      src: "https://example.com/image.jpg",
      width: undefined,
      height: undefined,
      preset: defaultStylePresets.img,
      attributes: {
        alt: "Test",
      },
      tagName: "img",
    } satisfies ImageNode);
  });

  test("passes tagName, id, className to img nodes", async () => {
    const { node } = await fromJsx(
      <img src="https://example.com/image.jpg" id="hero-image" className="rounded" alt="Test" />,
    );

    expect(node).toEqual({
      type: "image",
      src: "https://example.com/image.jpg",
      width: undefined,
      height: undefined,
      preset: defaultStylePresets.img,
      attributes: {
        alt: "Test",
      },
      tagName: "img",
      id: "hero-image",
      className: "rounded",
    } satisfies ImageNode);
  });

  test("converts img elements with width and height to ImageNode", async () => {
    const { node } = await fromJsx(
      <img src="https://example.com/image.jpg" width={100} height={100} alt="Test" />,
    );
    expect(node).toEqual({
      type: "image",
      src: "https://example.com/image.jpg",
      width: 100,
      height: 100,
      preset: defaultStylePresets.img,
      attributes: {
        width: "100",
        height: "100",
        alt: "Test",
      },
      tagName: "img",
    } satisfies ImageNode);
  });

  test("leaves a width or height in other units than pixels to the attributes", async () => {
    const { node } = await fromJsx(
      <div>
        <svg width="100%" height="2em" viewBox="0 0 2 1" />
        <svg width="24px" height={12} />
        <img src="https://example.com/image.jpg" width="50%" height="" />
      </div>,
    );

    expect(node).toMatchObject({
      type: "container",
      children: [
        {
          type: "image",
          width: undefined,
          height: undefined,
          attributes: { width: "100%", height: "2em" },
        },
        {
          type: "image",
          width: undefined,
          height: 12,
          attributes: { width: "24px", height: "12" },
        },
        {
          type: "image",
          width: undefined,
          height: undefined,
          attributes: { width: "50%", height: "" },
        },
      ],
    });
  });

  test("maps default tw property to node tw", async () => {
    const { node } = await fromJsx(<p tw="text-red-500">Hello</p>);

    expect(node).toEqual({
      type: "text",
      text: "Hello",
      preset: defaultStylePresets.p,
      tw: "text-red-500",
      tagName: "p",
    } satisfies TextNode);
  });

  test("maps configured tailwind classes property to node tw", async () => {
    const { node } = await fromJsx(
      {
        type: "p",
        props: {
          children: "Hello",
          classes: "text-red-500",
        },
      },
      { tailwindClassesProperty: "classes" },
    );

    expect(node).toEqual({
      type: "text",
      text: "Hello",
      preset: defaultStylePresets.p,
      tw: "text-red-500",
      tagName: "p",
    } satisfies TextNode);
  });

  test("handles img without src satisfies container", async () => {
    await expect(fromJsx(<img alt="No src" />)).rejects.toThrowError(
      "Image element must have a 'src' or 'srcSet' prop.",
    );
  });

  test("keeps an img that has only srcSet, as srcset", async () => {
    const { node } = await fromJsx(<img srcSet="a.png 1x, b.png 2x" />);

    expect(node).toMatchObject({
      type: "image",
      src: "",
      attributes: { srcset: "a.png 1x, b.png 2x" },
    });
    expect(fromHtml('<img srcset="a.png 1x">').node).toMatchObject({
      type: "image",
      src: "",
      attributes: { srcset: "a.png 1x" },
    });
  });

  test("keeps a sourceless img directly in a picture, for a source to give it", async () => {
    const Fallback = () => <img alt="A" />;
    const expected = {
      children: [
        { tagName: "source", attributes: { srcset: "a.png" } },
        { type: "image", src: "", tagName: "img" },
      ],
    };

    const { node } = await fromJsx(
      <picture>
        <source srcSet="a.png" />
        <Fallback />
      </picture>,
    );
    expect(node).toMatchObject(expected);
    expect(fromHtml('<picture><source srcset="a.png"><img alt="A"></picture>').node).toMatchObject(
      expected,
    );

    await expect(
      fromJsx(
        <picture>
          <div>
            <img />
          </div>
        </picture>,
      ),
    ).rejects.toThrowError("Image element must have");
    expect(() => fromHtml("<picture><div><img></div></picture>")).toThrowError(
      "Image element must have",
    );
  });

  test("handles external lucide-react icon", async () => {
    const { node } = await fromJsx(<User2 />);
    expect(node.type).toBe("image");
    expect("src" in node && node.src).toStartWith("<svg");
  });

  test("keeps a quoted fontFeatureSettings value beside an icon and text", async () => {
    const { node } = await fromJsx(
      <div style={{ fontFeatureSettings: "'ss01' on" }}>
        <User2 />
        Hello
      </div>,
    );

    expect(node).toEqual({
      type: "container",
      children: [
        expect.objectContaining({
          type: "image",
          src: expect.stringContaining("<svg"),
        }),
        {
          type: "text",
          text: "Hello",
          preset: defaultStylePresets.span,
        },
      ],
      preset: defaultStylePresets.div,
      style: expect.objectContaining({
        fontFeatureSettings: "'ss01' on",
      }),
      tagName: "div",
    });
  });

  test("handles deeply nested structures", async () => {
    const { node } = await fromJsx(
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
    );

    expect(node).toEqual({
      type: "container",
      children: [
        {
          type: "text",
          text: "Title",
          preset: defaultStylePresets.h1,
          tagName: "h1",
        },
        {
          type: "container",
          tagName: "div",
          preset: defaultStylePresets.div,
          children: [
            {
              type: "container",
              tagName: "p",
              children: [
                {
                  type: "text",
                  text: "Paragraph with ",
                  preset: defaultStylePresets.span,
                },
                {
                  type: "text",
                  text: "bold",
                  preset: defaultStylePresets.strong,
                  tagName: "strong",
                },
                {
                  type: "text",
                  text: " text",
                  preset: defaultStylePresets.span,
                },
              ],
              preset: defaultStylePresets.p,
            },
            {
              type: "container",
              tagName: "ul",
              preset: defaultStylePresets.ul,
              children: [
                {
                  type: "text",
                  text: "Item 1",
                  preset: defaultStylePresets.li,
                  tagName: "li",
                },
                {
                  type: "text",
                  text: "Item 2",
                  preset: defaultStylePresets.li,
                  tagName: "li",
                },
              ],
            },
          ],
        },
      ],
      preset: defaultStylePresets.div,
      tagName: "div",
    } satisfies ContainerNode);
  });

  test("handles promises", async () => {
    const promiseElement = Promise.resolve("Resolved text");
    const { node } = await fromJsx(promiseElement);
    expect(node).toEqual({
      type: "text",
      text: "Resolved text",
      preset: defaultStylePresets.span,
    } satisfies TextNode);
  });

  test("integration: fromJsx result as container children with complex JSX", async () => {
    // Test complex JSX structure that can be directly used as container children
    const { node } = await fromJsx(
      <div>
        <h1>Welcome</h1>
        <div>
          <span>Item 1</span>
          <span>Item 2</span>
        </div>
        <img src="https://example.com/logo.png" alt="Logo" />
      </div>,
    );

    const complexContainer = container({
      children: [node],
    });

    expect(complexContainer).toEqual({
      type: "container",
      children: [
        {
          type: "container",
          tagName: "div",
          preset: defaultStylePresets.div,
          children: [
            {
              type: "text",
              text: "Welcome",
              preset: defaultStylePresets.h1,
              tagName: "h1",
            },
            {
              type: "container",
              tagName: "div",
              preset: defaultStylePresets.div,
              children: [
                {
                  type: "text",
                  text: "Item 1",
                  preset: defaultStylePresets.span,
                  tagName: "span",
                },
                {
                  type: "text",
                  text: "Item 2",
                  preset: defaultStylePresets.span,
                  tagName: "span",
                },
              ],
            },
            {
              type: "image",
              src: "https://example.com/logo.png",
              width: undefined,
              height: undefined,
              preset: defaultStylePresets.img,
              attributes: {
                alt: "Logo",
              },
              tagName: "img",
            },
          ],
        },
      ],
    } satisfies ContainerNode);
  });

  test("handles svg elements", async () => {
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

    const { node } = await fromJsx(component);
    expect(node).toEqual({
      type: "image",
      src: renderToStaticMarkup(component),
      preset: defaultStylePresets.svg,
      attributes: {
        width: "60",
        height: "60",
        viewBox: "0 0 180 180",
        filter: "url(#logo-shadow)",
        xmlns: "http://www.w3.org/2000/svg",
      },
      tagName: "svg",
    });
  });

  test("passes tagName, id, className to svg nodes", async () => {
    const component = (
      <svg id="logo" className="icon" width="10" height="12" xmlns="http://www.w3.org/2000/svg">
        <title>Logo</title>
        <rect width="10" height="12" />
      </svg>
    );
    const { node } = await fromJsx(component);

    expect(node).toEqual({
      type: "image",
      src: renderToStaticMarkup(component),
      preset: defaultStylePresets.svg,
      attributes: {
        width: "10",
        height: "12",
        xmlns: "http://www.w3.org/2000/svg",
      },
      tagName: "svg",
      id: "logo",
      className: "icon",
    } satisfies ImageNode);
  });

  test("passes tagName, id, className to br text nodes", async () => {
    const { node } = await fromJsx(<br id="line-break" className="spacer" />);

    expect(node).toEqual({
      type: "text",
      text: "\n",
      preset: defaultStylePresets.br,
      tagName: "br",
      id: "line-break",
      className: "spacer",
    } satisfies TextNode);
  });

  test("collects JSX attributes into node metadata", async () => {
    const { node } = await fromJsx(
      <button type="button" data-kind="hero" aria-label="Promo" draggable hidden={false}>
        <img src="https://example.com/a.png" alt="Preview" draggable />
      </button>,
    );

    expect(node).toMatchObject({
      type: "container",
      tagName: "button",
      attributes: {
        type: "button",
        "data-kind": "hero",
        "aria-label": "Promo",
        draggable: "true",
      },
      children: [
        {
          type: "image",
          src: "https://example.com/a.png",
          tagName: "img",
          attributes: {
            alt: "Preview",
            draggable: "true",
          },
        },
      ],
    } satisfies ContainerNode);
  });

  test("writes defaultChecked as the checked attribute", async () => {
    const { node } = await fromJsx(<input type="checkbox" defaultChecked />);

    expect(node).toMatchObject({ attributes: { type: "checkbox", checked: "" } });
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
    const { node } = await fromJsx(element);

    expect(renderToStaticMarkup(element)).toBe(
      '<label for="name" data-on="false" aria-hidden="true" draggable="false" spellCheck="true" contentEditable="false" inert="">a</label>',
    );
    expect(node).toMatchObject({
      attributes: {
        for: "name",
        "data-on": "false",
        "aria-hidden": "true",
        draggable: "false",
        spellCheck: "true",
        contentEditable: "false",
        inert: "",
      },
    });
  });

  test("renames props as React DOM does", async () => {
    const form = <form acceptCharset="utf-8" />;
    const meta = <meta httpEquiv="refresh" />;

    expect(renderToStaticMarkup(form)).toBe('<form accept-charset="utf-8"></form>');
    expect(renderToStaticMarkup(meta)).toBe('<meta http-equiv="refresh"/>');
    expect((await fromJsx(form)).node).toMatchObject({ attributes: { "accept-charset": "utf-8" } });
    expect((await fromJsx({ type: "div", props: { httpEquiv: "refresh" } })).node).toMatchObject({
      attributes: { "http-equiv": "refresh" },
    });
  });

  test("writes a number id and lang as text", async () => {
    const { node } = await fromJsx({
      type: "div",
      props: { id: 5, lang: 5, children: "a" },
    });

    expect(node).toMatchObject({ id: "5", lang: "5" });
  });

  test("extracts style tag contents into css", async () => {
    const { node, css } = await fromJsx(
      <div>
        <style>{".box { color: red; }"}</style>
        <span>Hello</span>
      </div>,
    );

    expect(css).toEqual([".box { color: red; }"]);
    expect(node).toEqual({
      type: "container",
      tagName: "div",
      preset: defaultStylePresets.div,
      children: [
        {
          type: "text",
          text: "Hello",
          preset: defaultStylePresets.span,
          tagName: "span",
        },
      ],
    } satisfies ContainerNode);
  });

  test("extracts css from fragments and preserves order", async () => {
    const Wrapper = ({ children }: { children: ReactNode }) => <>{children}</>;

    const { node, css } = await fromJsx(
      <div>
        <Wrapper>
          <style>{".a { color: red; }"}</style>
        </Wrapper>
        <style>{".b { color: blue; }"}</style>
        <span>Content</span>
      </div>,
    );

    expect(css).toEqual([".a { color: red; }", ".b { color: blue; }"]);
    expect(node).toEqual({
      type: "container",
      tagName: "div",
      preset: defaultStylePresets.div,
      children: [
        {
          type: "text",
          text: "Content",
          preset: defaultStylePresets.span,
          tagName: "span",
        },
      ],
    } satisfies ContainerNode);
  });

  test("draws nothing for a boolean child", async () => {
    const { node } = await fromJsx(
      <div>
        {true}
        {false}
      </div>,
    );

    expect(node).toMatchObject({ type: "container", children: [] });
  });

  test("ignores boolean children while extracting style text", async () => {
    const { css } = await fromJsx(
      <style>
        {"body{"}
        {true}
        {"color:red;}"}
      </style>,
    );

    expect(css).toEqual(["body{color:red;}"]);
  });

  test("parses html dir field on text nodes", async () => {
    const { node } = await fromJsx(<div dir="rtl">Hello</div>);

    expect(node).toEqual({
      type: "text",
      text: "Hello",
      preset: defaultStylePresets.div,
      tagName: "div",
      dir: "rtl",
    } satisfies TextNode);
  });

  test("parses html dir field on container nodes", async () => {
    const { node } = await fromJsx(
      <div dir="ltr">
        <span>Content</span>
      </div>,
    );

    expect(node).toEqual({
      type: "container",
      children: [
        {
          type: "text",
          text: "Content",
          preset: defaultStylePresets.span,
          tagName: "span",
        },
      ],
      preset: defaultStylePresets.div,
      tagName: "div",
      dir: "ltr",
    } satisfies ContainerNode);
  });

  test("keeps a dir other than ltr or rtl as an attribute", async () => {
    const { node } = await fromJsx(<div dir="auto">Hello</div>);

    expect(node).toEqual({
      type: "text",
      text: "Hello",
      preset: defaultStylePresets.div,
      tagName: "div",
      attributes: { dir: "auto" },
    } satisfies TextNode);
  });

  test("parses html dir field on image nodes", async () => {
    const { node } = await fromJsx(<img src="https://example.com/a.png" dir="rtl" alt="test" />);

    expect(node).toEqual({
      type: "image",
      src: "https://example.com/a.png",
      width: undefined,
      height: undefined,
      preset: defaultStylePresets.img,
      attributes: {
        alt: "test",
      },
      tagName: "img",
      dir: "rtl",
    } satisfies ImageNode);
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
      const { node } = await fromJsx(element);

      expect(node).toEqual(fromHtml(renderToStaticMarkup(element)).node);
    }

    error.mockRestore();
  });
});

test("walks synchronous nested children without waiting and preserves asynchronous order", async () => {
  const first = Promise.withResolvers<string>();
  let visited = false;
  function* children() {
    for (let index = 0; index < 9; index++) {
      yield [[String(index)]];
    }
    visited = true;
    yield [first.promise, Promise.resolve("last")];
  }

  const result = fromJsx(children());
  expect(visited).toBe(true);
  first.resolve("first");
  const { node } = await result;
  expect(node.type).toBe("container");
  if (node.type === "container") {
    expect(node.children?.slice(-2).map((child) => child.type === "text" && child.text)).toEqual([
      "first",
      "last",
    ]);
  }
});
