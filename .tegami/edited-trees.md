---
packages:
  "@takumi-rs/wasm": patch
  takumi-pdf: patch
  takumi-paint: patch
---

# WebAssembly renders edits to the same node tree

Passing a tree to the same WebAssembly renderer twice could draw the first version again. Edits to child nodes now appear on the next call, even if you keep the same root.

```ts
const child = text("A");
const tree = container({ children: [child] });
await renderer.render(tree, options);
child.text = "B";
await renderer.render(tree, options); // Now draws B
```
