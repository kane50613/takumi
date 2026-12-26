---
packages:
  takumi-core: patch
---

# Warn about a CSS value Takumi cannot read

`display: flexx` or `transform: skeww(3deg)` vanished without a word. Takumi now warns about it, in a style sheet, a `style` attribute, and a style object.

```diff
  <style>p { display: flexx }</style>
+ takumi: ignored `display: flexx` at line 1, column 5 of its style sheet or `style` attribute, since takumi cannot read the value. Check its spelling.
```

It stays quiet where the value has a fallback or was written for another engine:

- Another declaration of the property in the same rule or style object was accepted, such as `display: block; display: run-in`.
- The property or value has a vendor prefix, such as `width: -moz-fit-content`.
- A style sheet rule matches no element.
- A style object holds `false`, which `condition && value` leaves behind, or an empty string.

A style object's invalid value already warned, and follows the same rules now. A property name inside an `@supports` condition no longer warns.

`--deny-warnings` now fails on a document with such a value.
