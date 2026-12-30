---
packages:
  takumi-core: patch
---

# An entity that an SVG image declares keeps its own meaning

An SVG image can declare an entity in its document type, such as `<!ENTITY sol "x">`. When HTML knows the same name, the renderer put in the character of HTML, also in the address of a font. Such a reference now stays as written.
