---
packages:
  "@takumi-rs/helpers": patch
---

# Hooks, context and async components work inside an SVG

- A component inside an `<svg>` that called a hook such as `useContext` or `useMemo` threw an error. An async component there, or a child of a context provider, was left out. They now render as they do outside an SVG.
- An `<svg>` no longer gets attributes for `ref`, event handlers and `false` props, and it draws `dangerouslySetInnerHTML`.
- `{true}` as a child drew the word "true". It now draws nothing, as in React.
