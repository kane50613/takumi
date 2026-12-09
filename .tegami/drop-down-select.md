---
packages:
  takumi-core: patch
---

# A drop-down `<select>` shows its selected option

A `<select>` without `multiple` or a `size` above 1 now draws as Chromium's drop-down box: the label of its selected option in a bordered box with the arrow, as wide as its widest option, where it drew every option's text side by side. The selected option follows HTML's selectedness rules, an option's `label` wins over its text, and a disabled select draws in the disabled colors. The options themselves get no box, whatever their style, for HTML and JSX alike.
