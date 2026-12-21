---
packages:
  takumi-js: major
---

# Export conditions pick the backend of `takumi-js`

You import `takumi-js` on every runtime, and the export conditions your bundler or runtime sets pick the backend. `workerd` and `browser` resolve it to WebAssembly, and every other runtime, such as Node.js, Bun, and Deno, renders on the native binding. The v2 `#backend` import map chose among eight conditions, which picked the wrong binding on some hosts. Nitro's Node.js and Bun presets now render natively without `exportConditions: ["!unwasm"]`, and its Cloudflare presets render with WebAssembly.

| Condition            | Backend                        |
| :------------------- | :----------------------------- |
| `workerd`, `browser` | WebAssembly, `@takumi-rs/wasm` |
| any other            | native, `@takumi-rs/core`      |

- `takumi-js/wasm` is removed. Import `takumi-js`, and add `workerd` or `browser` to your bundler's `resolve.conditions` to render with WebAssembly where it would pick the native binding.
- The `module` option is removed. The WebAssembly binary comes from `@takumi-rs/wasm/auto`, which picks the loader for the runtime.
- `takumi-js` no longer falls back to WebAssembly where the native addon cannot load, such as a WebContainer. Run Node.js with `--conditions=browser` there.

#### Migration

```diff
- import { render } from "takumi-js/wasm";
+ import { render } from "takumi-js";
```

```diff
- import module from "@takumi-rs/wasm/auto";
- await render(node, { width: 1200, height: 630, module });
+ await render(node, { width: 1200, height: 630 });
```

```diff
- node server.js
+ node --conditions=browser server.js
```
