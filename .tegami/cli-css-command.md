---
packages:
  takumi-cli: minor
  "@takumi-rs/cli": minor
  takumi-core: minor
---

# Add `takumi css` command to inspect supported CSS directly from the engine

`takumi css` lists every supported CSS property, at-rule, selector, unit, and function directly from `takumi-core`'s own style tables, answers single-property and prefix queries (`takumi css box-shadow`, `takumi css grid`, `takumi css backdrop-blur`), and emits structured JSON with `--json`.

```sh
takumi css box-shadow
takumi css --json
```

Unsupported-property warnings in the CLI now point to `takumi css <name>` and name the nearest supported property when one is known. Rust users can read the same catalog through `takumi-core`'s opt-in `css-catalog` feature.
