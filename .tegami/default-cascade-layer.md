---
packages:
  takumi-core: patch
---

# Accept `default` as a CSS cascade layer name, and reserve `revert-rule` wherever names are

Rules in `@layer default` now take part in the cascade, as do layer order statements such as `@layer reset, default;`, nested names such as `theme.default`, and structured CSS layer entries.

Counter names, `@font-face` family names, and `color-scheme` keywords now reject `revert-rule` like the other CSS-wide keywords.
