---
packages:
  "@takumi-rs/helpers": patch
---

# Text before an HTML comment is drawn

HTML parsing dropped the text right before a comment or a `<!...>` declaration. React's server renderer writes `<!-- -->` between adjacent text nodes, so a paragraph it rendered lost all but its last piece of text.

```html
<p>
  HELLO<!-- -->
  WORLD
</p>
<!-- Before: draws " WORLD" -->
<!-- After: draws "HELLO WORLD" -->
```
