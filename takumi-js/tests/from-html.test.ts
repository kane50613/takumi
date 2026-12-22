import { expect, test } from "bun:test";
import { fromHtml, render, TakumiError } from "../src";

const options = { width: 96, height: 64, format: "raw" } as const;

test.each([
  ['<div style="display: flex; gap: 4px"><b>a</b><i>b</i></div>'],
  ['<svg width="32" height="32"><circle cx="16" cy="16" r="12" fill="red"/></svg>'],
  ["<!doctype html><html><head><title>t</title></head><body><p>a</p></body></html>"],
  ["<style>p { color: red }</style><p>a</p><p>b</p>"],
])("renders the tree of %s as the HTML renders", async (html) => {
  const tree = await fromHtml(html);

  expect(await render(tree, options)).toEqual(await render(html, options));
});

test("resolves several top-level nodes to a fragment", async () => {
  expect(await fromHtml("<p>a</p><p>b</p>")).toEqual({
    children: [
      { tagName: "p", children: ["a"] },
      { tagName: "p", children: ["b"] },
    ],
  });
});

test("rejects a name an element tree cannot hold as invalid input", async () => {
  const error = await fromHtml('<div a"b="1"></div>').catch((caught: unknown) => caught);

  expect(error instanceof TakumiError && error.code).toBe("invalid-input");
});
