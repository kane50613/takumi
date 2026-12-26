---
packages:
  "@takumi-rs/helpers": patch
---

# Inline SVG in JSX keeps `xlinkHref` and custom properties

`<use xlinkHref="#a" />` in an inline `<svg>` now draws what it points at. It was written as `xlinkHref`, which SVG does not read. Every prop React DOM renames is now named the same way, including `xmlSpace`, `xmlLang`, `xmlnsXlink`, `tabIndex`, and `maskType`.

A custom property such as `--themeColor` in a `style` object now keeps its name. It was renamed to `--theme-color`, so `var(--themeColor)` did not resolve.
