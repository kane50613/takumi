---
packages:
  takumi-core: patch
---

# Accept `default` as a CSS cascade layer name, and reserve `revert-rule` in counter names, unquoted family names, and `color-scheme`

Rules in `@layer default` now take part in the cascade, as do layer order statements such as `@layer reset, default;`, nested names such as `theme.default`, and structured CSS layer entries.

Counter names, unquoted `@font-face` family names, and `color-scheme` keywords now reject `revert-rule` like the other CSS-wide keywords.

#### Migration

Rename a counter or `color-scheme` keyword named `revert-rule`, and quote a family named `revert-rule`.

```diff
- counter-reset: revert-rule;
+ counter-reset: revert-rule-count;
- color-scheme: revert-rule dark;
+ color-scheme: dark;
- @font-face { font-family: revert-rule; src: url(font.woff2); }
+ @font-face { font-family: "revert-rule"; src: url(font.woff2); }
```
