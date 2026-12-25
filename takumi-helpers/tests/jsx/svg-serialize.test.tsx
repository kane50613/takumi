import { expect, test } from "bun:test";
import { createElement, forwardRef, memo, StrictMode } from "react";
import { renderToStaticMarkup } from "react-dom/server";

import { serializeSvg } from "../../src/jsx/svg";

function expectReactDomMarkup(component: Parameters<typeof serializeSvg>[0]) {
  expect(serializeSvg(component)).toBe(renderToStaticMarkup(component));
}

test("serializeSvg matches react-dom server output for SVG", () => {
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

  expectReactDomMarkup(component);
});

test("serializeSvg handles camelCase SVG props and boolean attributes", () => {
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

  expectReactDomMarkup(component);
});

test("serializeSvg preserves style objects and converts camelCase style keys", () => {
  const component = (
    <svg xmlns="http://www.w3.org/2000/svg">
      <rect style={{ strokeWidth: 2, strokeDasharray: "4 2" }} />
      <text style={{ fontSize: 12, lineHeight: 1.5, letterSpacing: 0 }} />
    </svg>
  );

  expectReactDomMarkup(component);
});

test("serializeSvg emits fragment children, including from components", () => {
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

  expectReactDomMarkup(component);
});

test("serializeSvg renders memo and forwardRef children", () => {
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

  expectReactDomMarkup(component);
});

test("serializeSvg adds xmlns when not provided", () => {
  const component = (
    <svg>
      <rect x="0" y="0" width="10" height="10" />
    </svg>
  );

  const expected = renderToStaticMarkup(
    <svg xmlns="http://www.w3.org/2000/svg">
      <rect x="0" y="0" width="10" height="10" />
    </svg>,
  );

  const actual = serializeSvg(component);

  expect(actual).toBe(expected);
});

test("serializeSvg escapes text and attribute values like react-dom", () => {
  const payload = `</title><image href="data:image/png;base64,AAAA" width='9999'/><title>&amp;`;
  const component = (
    <svg xmlns="http://www.w3.org/2000/svg">
      <title>{payload}</title>
      <text fill={payload}>{payload}</text>
    </svg>
  );

  const expected = renderToStaticMarkup(component);
  const actual = serializeSvg(component);

  expect(actual).toBe(expected);
  expect(actual).not.toContain("<image");
});

test("serializeSvg rejects element and attribute names that break out of the tag", () => {
  expect(() => serializeSvg(<svg>{createElement('g><image href="x"/><g', null)}</svg>)).toThrow(
    "Invalid SVG element name",
  );
  expect(() => serializeSvg(<svg>{createElement("rect", { 'x="0"/><image': 1 })}</svg>)).toThrow(
    "Invalid SVG attribute name",
  );
});

test("serializeSvg keeps valid style values that contain semicolons", () => {
  const style: Record<string, string> = {
    fontFamily: '"Noto Sans; TC", serif',
    fill: "url(data:image/png;base64,AAAA)",
    "--色": "red",
  };
  expectReactDomMarkup(<svg xmlns="http://www.w3.org/2000/svg" style={style} />);
  expect(serializeSvg(<svg style={{ stroke: "blue;" }} />)).toContain('style="stroke:blue;"');
});

test("serializeSvg drops an empty style object", () => {
  expectReactDomMarkup(<svg xmlns="http://www.w3.org/2000/svg" style={{}} />);
});

test("serializeSvg skips nullish, boolean, and empty style values", () => {
  // Untyped input, such as JSON, reaches the serializer with null and boolean values too.
  const untyped = JSON.parse('{ "opacity": null, "visibility": false, "fill": "red" }');

  expectReactDomMarkup(<svg xmlns="http://www.w3.org/2000/svg" style={untyped} />);
  expectReactDomMarkup(
    <svg
      xmlns="http://www.w3.org/2000/svg"
      style={{ transform: undefined, stroke: "", fill: "red" }}
    />,
  );
  expectReactDomMarkup(<svg xmlns="http://www.w3.org/2000/svg" style={{ opacity: undefined }} />);
});

test("serializeSvg rejects style entries that leave their declaration", () => {
  const injectedProperty: Record<string, string> = { "fill:red;stroke": "blue" };

  expect(() => serializeSvg(<svg style={injectedProperty} />)).toThrow(
    "Invalid SVG style property",
  );

  for (const fill of ["red;filter:url(#x)", '"red', "url(#x", "red)", "red/*", "red\\"]) {
    expect(() => serializeSvg(<svg style={{ fill }} />)).toThrow("Invalid SVG style value");
  }
});

test("serializeSvg keeps camelCase attributes SVG itself spells in camelCase", () => {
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

  expectReactDomMarkup(component);
});

test("serializeSvg names props as react-dom does", () => {
  const component = (
    <svg
      xmlns="http://www.w3.org/2000/svg"
      xmlnsXlink="http://www.w3.org/1999/xlink"
      xmlSpace="preserve"
      xmlLang="en"
      tabIndex={0}
    >
      <defs>
        <path id="a" {...{ maskType: "alpha" }} />
      </defs>
      <use xlinkHref="#a" xlinkTitle="a" />
    </svg>
  );

  expectReactDomMarkup(component);
});

test("serializeSvg keeps the name of a custom property", () => {
  const component = (
    <svg xmlns="http://www.w3.org/2000/svg">
      <rect style={{ "--themeColor": "red", fill: "var(--themeColor)" }} />
    </svg>
  );

  expectReactDomMarkup(component);
});
