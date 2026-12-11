---
packages:
  takumi-core: patch
---

# A closed `<details>` shows only its summary

A `<details>` without `open` now draws its `<summary>` alone, as HTML renders it, where it drew all of its content. The summary carries the disclosure triangle, closed or open, and a `<details>` without one gets the default `Details` summary. What a closed `<details>` hides stays hidden whatever its style, for HTML and JSX alike.
