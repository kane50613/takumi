---
packages:
  takumi-core: patch
---

# Breaking a line no longer panics on some Arabic text

Text whose last safe break fell after the chosen line break, such as a line of Arabic tatweels mixed with punctuation, used to panic during layout. With `panic = "abort"` in the Node.js bindings, that ended the whole process. The line end now shapes again from the start of the line.
