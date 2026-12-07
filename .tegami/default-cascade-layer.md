---
packages:
  takumi-core: patch
---

# Accept `default` as a CSS cascade layer name

Rules in `@layer default` now participate in the cascade. Layer order statements, nested names such as `theme.default`, and structured CSS layer entries also accept the name.
