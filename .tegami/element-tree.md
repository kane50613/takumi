---
packages:
  takumi-core: major
  takumi: major
  takumi-js: major
  "@takumi-rs/core": major
  "@takumi-rs/wasm": major
  takumi-pdf: major
  takumi-paint: major
---

# Documents are element trees, read like HTML

Takumi 3 renders JSX, an HTML string, or an element tree: `{ tag, attrs, style, children }`, where `style` is CSS text and a child is an element, text, a list, or `{ html }` markup. The renderer reads an element tree the way it reads HTML, so a tag gets Chromium's default styles, `<style>` elements in JSX or a tree apply as they do in a page, and SVG, images, and tables behave the same whichever way the document was written.

A v2 node tree (`{ type: "container", ... }`) is no longer read, and nothing guesses whether an object is one. `render` tells inputs apart by the marks their owners give them: a string is HTML, Hono's escaped markup is HTML, a React or Preact element is JSX, and any other object is an element tree, which the renderer checks against a closed set of keys. Convert stored v2 trees with `fromV2Node`.

`defaultStylePresets`, the `defaultStyles` JSX option, and the `preset` field are removed. Restyle a tag with CSS instead. `fromJsx` returns the element tree it renders to, with no separate `css`.

An invalid value in a `style` attribute or JSX style object warns, naming the declaration and where it was. A style sheet still drops an invalid value without a warning, as a browser does. A JSX style entry that would not stay one declaration, such as `{ fill: "red;stroke:blue" }`, is dropped with a warning instead of throwing.

Each element's inline style goes in its `style` key, and an element tree with `style` in `attrs` is rejected. Tag and attribute names read case-insensitively, as in HTML. JSX is recognized by React's or Preact's element mark, so a hand-built `{ type, props }` object is no longer JSX. Use `createElement` or an element tree. Each scene of an animation is its own document, so a `<style>` in one scene no longer styles the others. Put shared rules in `css`.

#### Migration

```diff
- const node = { type: "container", tagName: "div", style: { padding: 32 }, children: [
-   { type: "text", text: "Hello" },
- ] };
+ const node = { tag: "div", style: "padding: 32px", children: ["Hello"] };

  await render(node, { width: 1200, height: 630 });
```

```diff
+ import { fromV2Node } from "takumi-js";

- await render(storedTree, options);
+ await render(fromV2Node(storedTree), options);
```

```diff
- const { node, css } = await fromJsx(<Card />);
- await render(node, { css });
+ await render(<Card />);
```

A v2 node without a `tagName` converts to a `span`, and a `tagName` now brings that tag's default styles, as it does in HTML.
