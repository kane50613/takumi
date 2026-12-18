import { expect, spyOn, test } from "bun:test";
import { createElement, forwardRef, memo, StrictMode, type ReactElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { ELEMENT_NODE, parse, TEXT_NODE, type Node as MarkupNode } from "ultrahtml";
import { fromJsx, type JsxChild } from "../../src/jsx";

const entities: Record<string, string> = { lt: "<", gt: ">", amp: "&", quot: '"', "#x27": "'" };

function decode(text: string): string {
  return text.replace(/&(lt|gt|amp|quot|#x27);/g, (_, name: string) => entities[name] ?? name);
}

/** Merges neighbouring strings, which React DOM's markup cannot tell apart. */
function joinText(children: JsxChild[]): JsxChild[] {
  const joined: JsxChild[] = [];

  for (const child of children) {
    const last = joined.at(-1);

    if (typeof child === "string" && typeof last === "string") {
      joined[joined.length - 1] = last + child;
    } else {
      joined.push(child);
    }
  }

  return joined;
}

/** The element tree React DOM's markup stands for. */
function treeOfMarkup(nodes: MarkupNode[]): JsxChild[] {
  const children: JsxChild[] = [];

  for (const node of nodes) {
    if (node.type === TEXT_NODE && node.value !== "") {
      children.push(decode(node.value));
    } else if (node.type === ELEMENT_NODE) {
      const { style, ...attributes } = node.attributes;
      const attrs = Object.fromEntries(
        Object.entries(attributes).map(([name, value]) => [name, decode(value)]),
      );

      children.push({
        tagName: node.name,
        attributes: attrs,
        ...(style === undefined ? {} : { style: decode(style) }),
        children: treeOfMarkup(node.children),
      });
    }
  }

  return joinText(children);
}

/** The tree `fromJsx` builds, with attribute values written as text and strings joined. */
function writeAttributes(children: JsxChild[]): JsxChild[] {
  return joinText(
    children.map((child) => {
      if (typeof child === "string" || "html" in child) {
        return child;
      }

      return {
        ...child,
        attributes: Object.fromEntries(
          Object.entries(child.attributes).map(([name, value]) => [name, String(value)]),
        ),
        children: writeAttributes(child.children),
      };
    }),
  );
}

async function expectReactDomTree(component: ReactElement) {
  const expected = treeOfMarkup(parse(renderToStaticMarkup(component)).children);

  expect(writeAttributes(await fromJsx(component))).toEqual(expected);
}

test("an svg matches the tree of React DOM's markup", async () => {
  const component = (
    <svg width="60" height="60" viewBox="0 0 180 180" xmlns="http://www.w3.org/2000/svg">
      <title>Logo</title>
      <circle cx="90" cy="90" r="86" fill="url(#logo-iconGradient)" />
      <defs>
        <linearGradient id="logo-iconGradient" gradientTransform="rotate(45)">
          <stop offset="45%" stopColor="black" />
          <stop offset="100%" stopColor="white" />
        </linearGradient>
      </defs>
    </svg>
  );

  await expectReactDomTree(component);
});

test("an svg handles camelCase SVG props and boolean attributes", async () => {
  const component = (
    <svg xmlns="http://www.w3.org/2000/svg">
      <defs>
        <filter id="f" colorInterpolationFilters="sRGB">
          <feDropShadow dx="0" dy="0" stdDeviation="4" floodColor="white" floodOpacity="1" />
        </filter>
      </defs>
      <rect x="0" y="0" width="10" height="10" fillOpacity={0.5} focusable />
    </svg>
  );

  await expectReactDomTree(component);
});

test("an svg preserves style objects and converts camelCase style keys", async () => {
  const component = (
    <svg xmlns="http://www.w3.org/2000/svg">
      <rect style={{ strokeWidth: 2, strokeDasharray: "4 2" }} />
      <text style={{ fontSize: 12, lineHeight: 1.5, letterSpacing: 0 }} />
    </svg>
  );

  await expectReactDomTree(component);
});

test("an svg emits fragment children, including from components", async () => {
  const Bars = () => (
    <>
      <rect x="0" width="10" height="10" />
      <rect x="20" width="10" height="10" />
    </>
  );

  const component = (
    <svg xmlns="http://www.w3.org/2000/svg">
      <>
        <circle cx="5" cy="5" r="5" />
      </>
      <Bars />
      <StrictMode>
        <rect x="40" />
      </StrictMode>
    </svg>
  );

  await expectReactDomTree(component);
});

test("an svg renders memo and forwardRef children", async () => {
  const Memoized = memo(() => <rect x="0" width="10" height="10" />);
  const Forwarded = forwardRef<SVGCircleElement>((_props, ref) => (
    <circle ref={ref} cx="5" cy="5" r="5" />
  ));

  const component = (
    <svg xmlns="http://www.w3.org/2000/svg">
      <Memoized />
      <Forwarded />
    </svg>
  );

  await expectReactDomTree(component);
});

test("an svg writes text and attribute values as React DOM does, without making elements of them", async () => {
  const payload = `</title><image href="data:image/png;base64,AAAA" width='9999'/><title>&amp;`;
  const component = (
    <svg xmlns="http://www.w3.org/2000/svg">
      <title>{payload}</title>
      <text fill={payload}>{payload}</text>
    </svg>
  );

  await expectReactDomTree(component);
  expect(JSON.stringify(await fromJsx(component))).not.toContain('"tagName":"image"');
});

test("element and attribute names stay one element and one attribute", async () => {
  const [group] = await fromJsx(<svg>{createElement('g><image href="x"/><g', null)}</svg>);
  const [rect] = await fromJsx(<svg>{createElement("rect", { 'x="0"/><image': 1 })}</svg>);

  expect(group).toEqual({
    tagName: "svg",
    attributes: {},
    children: [{ tagName: 'g><image href="x"/><g', attributes: {}, children: [] }],
  });
  expect(rect).toEqual({
    tagName: "svg",
    attributes: {},
    children: [{ tagName: "rect", attributes: { 'x="0"/><image': 1 }, children: [] }],
  });
});

test("an svg keeps valid style values that contain semicolons", async () => {
  const style: Record<string, string> = {
    fontFamily: '"Noto Sans; TC", serif',
    fill: "url(data:image/png;base64,AAAA)",
    "--色": "red",
  };
  await expectReactDomTree(<svg xmlns="http://www.w3.org/2000/svg" style={style} />);
  expect(await fromJsx(<svg style={{ stroke: "blue;" }} />)).toEqual([
    { tagName: "svg", attributes: {}, style: "stroke:blue;", children: [] },
  ]);
});

test("an svg drops an empty style object", async () => {
  await expectReactDomTree(<svg xmlns="http://www.w3.org/2000/svg" style={{}} />);
});

test("an svg skips nullish, boolean, and empty style values", async () => {
  // Untyped input, such as JSON, reaches the serializer with null and boolean values too.
  const untyped = JSON.parse('{ "opacity": null, "visibility": false, "fill": "red" }');

  await expectReactDomTree(<svg xmlns="http://www.w3.org/2000/svg" style={untyped} />);
  await expectReactDomTree(
    <svg
      xmlns="http://www.w3.org/2000/svg"
      style={{ transform: undefined, stroke: "", fill: "red" }}
    />,
  );
  await expectReactDomTree(
    <svg xmlns="http://www.w3.org/2000/svg" style={{ opacity: undefined }} />,
  );
});

test("a style entry that would leave its declaration is dropped with a warning", async () => {
  const warn = spyOn(console, "warn").mockImplementation(() => {});

  try {
    const injectedProperty: Record<string, string> = { "fill:red;stroke": "blue", opacity: "0.5" };
    const fills = [
      "red;filter:url(#x)",
      '"red',
      "url(#x",
      "red)",
      "red/*",
      "red\\",
      '"red\n;opacity:0;--x:"',
    ];

    expect(await fromJsx(<svg style={injectedProperty} />)).toEqual([
      { tagName: "svg", attributes: {}, style: "opacity:0.5", children: [] },
    ]);

    for (const fill of fills) {
      expect(await fromJsx(<svg style={{ fill }} />)).toEqual([
        { tagName: "svg", attributes: {}, style: undefined, children: [] },
      ]);
    }

    expect(warn).toHaveBeenCalledTimes(1 + fills.length);
    expect(String(warn.mock.calls[0]?.[0])).toContain("invalid value `fill:red;stroke: blue`");
  } finally {
    warn.mockRestore();
  }
});

test("an svg keeps camelCase attributes SVG itself spells in camelCase", async () => {
  const component = (
    <svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10" preserveAspectRatio="none">
      <clipPath id="c" clipPathUnits="objectBoundingBox">
        <rect width="1" height="1" />
      </clipPath>
      <text
        dominantBaseline="middle"
        renderingIntent="auto"
        strikethroughPosition="1"
        strikethroughThickness="1"
        xHeight="5"
      >
        A
      </text>
    </svg>
  );

  await expectReactDomTree(component);
});
