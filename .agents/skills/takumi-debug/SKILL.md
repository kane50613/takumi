---
name: takumi-debug
description: Use when a Takumi render differs from Chromium or from what the template intends, such as a missing or misplaced element, an ignored style, a wrong color, or clipped text. For missing characters, use takumi-fonts. For load errors, use takumi-deploy.
---

# Debug a Takumi render

Read the paint tree before you change the template. It lists every box, text run, and image with its rectangle on the canvas, so it shows where an element went without guessing from pixels.

## Steps

1. **Reproduce at a fixed size.** Build one input that shows the difference, with the same `width`, `height`, `css`, and `fonts` the real render uses. For an HTML file or URL, render it with `takumi card.html -o card.png --width 1200 --height 630` (or test a hypothesis with `--css 'selector{...}'`) and open the image. If a remote URL warns that the page builds its content with JavaScript, the server returned an empty shell without running scripts. Done when you have that input and an image that shows the problem.

2. **Read the paint tree.**
   - For an HTML file or URL, run `takumi paint card.html --width 1200 --height 630` (prints to stdout without `-o`, add `--format json` for JSON). [cli/paint.md](https://takumi.kane.tw/docs/cli/paint.md) explains its markers for offscreen, empty, and unpainted nodes.
   - For React JSX, install `takumi-paint` as a dev dependency and print each node:

     ```tsx
     import { paint } from "takumi-paint";

     const tree = await paint(<Card />, { width: 1200, height: 630 });

     for (const node of tree.nodes) {
       console.log(node.type, node.element?.tagName, node.element?.className, node.bounds);
     }
     ```

     `paint` takes image bytes, not URLs, so a remote image paints as missing there. Done when you can name the wrong node and point at the line or field that shows it.

3. **Read what the render dropped.** `takumi paint` prints dropped declarations and at-rules under `ignored`, and `takumi-paint` exposes the same list in `tree.ignoredDeclarations`. An entry has the `property` and `value` as written, a `reason` of `unknown-property`, `invalid-value`, or `unknown-at-rule`, and an `origin` of `style-attribute`, `style-sheet`, or `style-object`. Done when you have checked each entry against the declarations the wrong node uses.

4. **Check each declaration on that node.** Look up every property it sets in [reference/css-properties.md](https://takumi.kane.tw/docs/reference/css-properties.md). The same reference describes which declarations are skipped. "Where it differs from a browser" in [concepts.md](https://takumi.kane.tw/docs/concepts.md) covers pseudo-classes and `@media`. Done when every declaration on the node is supported with the value it uses, or you have found the one that is not.

5. **Compare with Chromium.** Open the same markup in Chromium at the same viewport. Done when the difference falls in one of these cases:
   - Chromium draws the same thing, so the template is wrong. Fix the template.
   - The declaration is unsupported. Replace it with a supported one and check the image again.
   - Chromium differs and every declaration is supported. Draft an issue for the user with the minimal input, both images, and the paint tree.
