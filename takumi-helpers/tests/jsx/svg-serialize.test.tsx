import { expect, test } from "bun:test";
import {
  createContext,
  createElement,
  forwardRef,
  memo,
  StrictMode,
  useContext,
  useId,
  useMemo,
} from "react";
import { renderToStaticMarkup } from "react-dom/server";

import { fromJsx } from "../../src/jsx";
import { serializeSvg } from "../../src/jsx/svg";

async function expectReactDomMarkup(component: Parameters<typeof serializeSvg>[0]) {
  expect(await serializeSvg(component)).toBe(renderToStaticMarkup(component));
}

test("serializeSvg matches react-dom server output for SVG", async () => {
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

  await expectReactDomMarkup(component);
});

test("serializeSvg handles camelCase SVG props and boolean attributes", async () => {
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

  await expectReactDomMarkup(component);
});

test("serializeSvg preserves style objects and converts camelCase style keys", async () => {
  const component = (
    <svg xmlns="http://www.w3.org/2000/svg">
      <rect style={{ strokeWidth: 2, strokeDasharray: "4 2" }} />
      <text style={{ fontSize: 12, lineHeight: 1.5, letterSpacing: 0 }} />
    </svg>
  );

  await expectReactDomMarkup(component);
});

test("serializeSvg emits fragment children, including from components", async () => {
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

  await expectReactDomMarkup(component);
});

test("serializeSvg renders memo and forwardRef children", async () => {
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

  await expectReactDomMarkup(component);
});

test("serializeSvg adds xmlns when not provided", async () => {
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

  const actual = await serializeSvg(component);

  expect(actual).toBe(expected);
});

test("serializeSvg escapes text and attribute values like react-dom", async () => {
  const payload = `</title><image href="data:image/png;base64,AAAA" width='9999'/><title>&amp;`;
  const component = (
    <svg xmlns="http://www.w3.org/2000/svg">
      <title>{payload}</title>
      <text fill={payload}>{payload}</text>
    </svg>
  );

  const expected = renderToStaticMarkup(component);
  const actual = await serializeSvg(component);

  expect(actual).toBe(expected);
  expect(actual).not.toContain("<image");
});

test("serializeSvg rejects element and attribute names that break out of the tag", async () => {
  await expect(
    serializeSvg(<svg>{createElement('g><image href="x"/><g', null)}</svg>),
  ).rejects.toThrow("Invalid SVG element name");
  await expect(
    serializeSvg(<svg>{createElement("rect", { 'x="0"/><image': 1 })}</svg>),
  ).rejects.toThrow("Invalid SVG attribute name");
});

test("serializeSvg keeps valid style values that contain semicolons", async () => {
  const style: Record<string, string> = {
    fontFamily: '"Noto Sans; TC", serif',
    fill: "url(data:image/png;base64,AAAA)",
    "--色": "red",
  };
  await expectReactDomMarkup(<svg xmlns="http://www.w3.org/2000/svg" style={style} />);
  expect(await serializeSvg(<svg style={{ stroke: "blue;" }} />)).toContain('style="stroke:blue;"');
});

test("serializeSvg drops an empty style object", async () => {
  await expectReactDomMarkup(<svg xmlns="http://www.w3.org/2000/svg" style={{}} />);
});

test("serializeSvg skips nullish, boolean, and empty style values", async () => {
  // Untyped input, such as JSON, reaches the serializer with null and boolean values too.
  const untyped = JSON.parse('{ "opacity": null, "visibility": false, "fill": "red" }');

  await expectReactDomMarkup(<svg xmlns="http://www.w3.org/2000/svg" style={untyped} />);
  await expectReactDomMarkup(
    <svg
      xmlns="http://www.w3.org/2000/svg"
      style={{ transform: undefined, stroke: "", fill: "red" }}
    />,
  );
  await expectReactDomMarkup(
    <svg xmlns="http://www.w3.org/2000/svg" style={{ opacity: undefined }} />,
  );
});

test("serializeSvg rejects style entries that leave their declaration", async () => {
  const injectedProperty: Record<string, string> = { "fill:red;stroke": "blue" };

  await expect(serializeSvg(<svg style={injectedProperty} />)).rejects.toThrow(
    "Invalid SVG style property",
  );

  for (const fill of ["red;filter:url(#x)", '"red', "url(#x", "red)", "red/*", "red\\"]) {
    await expect(serializeSvg(<svg style={{ fill }} />)).rejects.toThrow("Invalid SVG style value");
  }
});

test("serializeSvg keeps camelCase attributes SVG itself spells in camelCase", async () => {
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

  await expectReactDomMarkup(component);
});

test("serializeSvg names props as react-dom does", async () => {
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

  await expectReactDomMarkup(component);
});

test("serializeSvg keeps the name of a custom property", async () => {
  const component = (
    <svg xmlns="http://www.w3.org/2000/svg">
      <rect style={{ "--themeColor": "red", fill: "var(--themeColor)" }} />
    </svg>
  );

  await expectReactDomMarkup(component);
});

test("serializeSvg writes no attribute for refs, handlers, and false props", async () => {
  await expectReactDomMarkup(
    <svg xmlns="http://www.w3.org/2000/svg" focusable={false} aria-hidden={true}>
      <circle
        ref={() => {}}
        r="2"
        {...{ hidden: false }}
        onClick={() => {}}
        suppressHydrationWarning
      />
      <g dangerouslySetInnerHTML={{ __html: '<path d="M0 0"></path>' }} />
    </svg>,
  );
});

const Radius = createContext(1);

function Dot() {
  const width = useMemo(() => 3, []);

  return <circle r={useContext(Radius)} strokeWidth={width} />;
}

test("components inside an svg use hooks and see the context around them", async () => {
  const { node } = await fromJsx(
    <Radius.Provider value={9}>
      <svg>
        <Dot />
        <Radius.Provider value={4}>
          <Dot />
        </Radius.Provider>
        <Radius.Consumer>{(radius) => <circle r={radius} />}</Radius.Consumer>
      </svg>
    </Radius.Provider>,
  );

  expect(node).toMatchObject({
    src: '<svg xmlns="http://www.w3.org/2000/svg"><circle r="9" stroke-width="3"></circle><circle r="4" stroke-width="3"></circle><circle r="9"></circle></svg>',
  });
});

test("an async component inside an svg renders", async () => {
  const Later = async () => <circle r="4" />;

  expect(
    await serializeSvg(
      <svg xmlns="http://www.w3.org/2000/svg">
        <Later />
      </svg>,
    ),
  ).toBe('<svg xmlns="http://www.w3.org/2000/svg"><circle r="4"></circle></svg>');
});

test("ids made inside and outside an svg differ", async () => {
  const Named = () => <title id={useId()} />;
  const Outside = () => <p id={useId()}>a</p>;
  const { node } = await fromJsx(
    <div>
      <Outside />
      <svg>
        <Named />
      </svg>
      <svg>
        <Named />
      </svg>
    </div>,
  );
  const ids = JSON.stringify(node).match(/:t\d+-\d+:/g);

  expect(new Set(ids).size).toBe(3);
});
