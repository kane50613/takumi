---
packages:
  takumi-core: minor
---

# `@page` rules need the `fragmentation` feature

Builds without paged layout no longer compile the `@page` parser. Without `fragmentation`, an `@page` rule is skipped like any other unknown at-rule, and `takumi_core::style::page_rule` and the `@page` methods on `StyleSheet` are gone. Image renders never read `@page`, so their output does not change.

#### Migration

Enable `fragmentation` to keep parsing and reading `@page` rules.

```diff
 [dependencies]
-takumi-core = "0.39"
+takumi-core = { version = "0.39", features = ["fragmentation"] }
```
