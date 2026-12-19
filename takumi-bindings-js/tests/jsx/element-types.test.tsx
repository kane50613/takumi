import { describe, expect, test } from "bun:test";
import { h } from "preact";
import { createElement as createCompatElement } from "preact/compat";
import { createElement, Profiler, StrictMode, Suspense, type ReactElement } from "react";
import { fromJsx } from "../../src/jsx";
import type { ReactElementLike } from "../../src/types";

function Component() {
  return <div>text</div>;
}

// Type guards: every element shape a supported runtime hands us stays assignable to
// ReactElementLike, so callers never need a cast. preact/compat types `$$typeof` as
// `symbol | string`, and a propless component widens to `FunctionComponentElement<never>`.
const guards = {
  jsx: (<Component />) satisfies ReactElementLike,
  reactElement: createElement(
    "div",
    null,
    "text",
  ) satisfies ReactElement satisfies ReactElementLike,
  propless: createElement(Component) satisfies ReactElementLike,
  preactVNode: h("div", null, "text") satisfies ReactElementLike,
  preactCompat: createCompatElement("div", null, "text") satisfies ReactElementLike,
};

describe("element types", () => {
  test("every runtime's element renders", async () => {
    for (const element of Object.values(guards)) {
      expect(await fromJsx(element)).toEqual([
        { tagName: "div", attributes: {}, children: ["text"] },
      ]);
    }
  });

  test("a symbol element type renders its children", async () => {
    const wrappers = [StrictMode, Suspense, Profiler, Symbol.for("custom.fragment")];

    for (const type of wrappers) {
      const tree = await fromJsx({
        $$typeof: Symbol.for("react.transitional.element"),
        type,
        props: { id: "wrapper", onRender() {}, children: <div>text</div> },
      });

      expect(tree).toEqual([{ tagName: "div", attributes: {}, children: ["text"] }]);
    }
  });
});
