---
packages:
  takumi-cli: minor
  "@takumi-rs/cli": minor
---

# One command for every format, and web pages as input

`takumi <input> -o <output>` renders every format, and the extension of the output picks it. The `image` and `pdf` commands are gone.

- The input can be an `http://` or `https://` address. takumi draws the HTML the server sends and runs no scripts. A local file may fetch public addresses with `--allow-net`.
- A file outside the readable directories is skipped with a warning. It ended the command with exit code 3 before.
- `takumi paint` prints to standard output without `-o`.
- An `.svg` input is as wide as the SVG says and has no margin around it.
- An input such as `.tsx`, `.md`, or `.png` is an error that says what takumi reads. It was drawn as text before.

#### Migration

```diff
- takumi image card.html -o card.png
- takumi pdf invoice.html -o invoice.pdf
+ takumi card.html -o card.png
+ takumi invoice.html -o invoice.pdf
```
