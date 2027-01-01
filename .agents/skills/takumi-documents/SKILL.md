---
name: takumi-documents
description: Use when the user wants a finished PDF file made from Markdown, such as a guide, handout or README, or one page for each row of a list, such as certificates, badges, labels or letters from a CSV.
---

# PDF files with the takumi command line

`takumi` turns HTML and CSS into a PDF without a browser. Run it with `bunx @takumi-rs/cli`, or as `takumi` when it is installed. `takumi pdf --help` lists the flags, and the docs are at `https://takumi.kane.tw/docs/cli.md`. Design as richly as you would for a browser: grid, flexbox, tables, gradients, SVG and `border-radius` all work.

## What differs from a browser

- There is no JavaScript, no network and no system font. Put images and font files beside the HTML.
- The CLI’s built-in font covers Latin and most Cyrillic, and `monospace` falls back to it without a warning. For code or another script pass `--font FILE` and name its family in `font-family`.
- Write a chart as inline SVG or as boxes with a width in percent. Put its labels in HTML, because `<text>` in an SVG needs a font of its own.
- `@page` sets the paper, and its margin boxes draw the running header and footer. `<thead>` repeats on every page, and so does `<tfoot>`, so a grand total goes after the table.
  ```css
  @page {
    size: A4;
    margin: 16mm;
    @bottom-right {
      content: counter(page) " / " counter(pages);
      font-size: 9pt;
    }
  }
  h2,
  h3 {
    break-after: avoid;
  }
  tr,
  figure,
  .card {
    break-inside: avoid;
  }
  ```
- For a printed card, set the finished size and bleed separately. `@page { size: 90mm 54mm; margin: 0; bleed: 3mm; background: #12363c }` fills the bleed with color. For a photo cropped to 96 × 60 mm proportions, use `background: url(card.jpg) center / calc(100% + 6mm) calc(100% + 6mm) no-repeat` in that rule. Add `marks: crop` when the printer asks for cutting guides.
- `break-before: page` starts a page. For one page per row use `@page { margin: 0 }`, `body { margin: 0 }` and `section { height: 100vh; break-after: page; }`.
- `text-fit: shrink` with `white-space: nowrap` fits a long name into its box.

## Steps

1. **Collect the facts.** List every number, name and date the file must hold, and work out totals in a script. For a CSV, JSON or a list, let the script write the HTML too. Done when each fact has a source.

2. **Write the HTML**, with what the reader opens the file for at the top and the largest. Use the whole page: text at a comfortable reading size, and room given to panels and spacing before a page is left half empty. Done when every fact of step 1 is in it.
   - Markdown: convert it with a script. Code gets a monospace font file, `white-space: pre-wrap`, `overflow-wrap: anywhere`, a background and `box-decoration-break: clone`. Wide table cells get `overflow-wrap: anywhere`.

3. **Render** with `takumi pdf doc.html -o doc.pdf --outline --deny-warnings`. A warning names a font, an image or a CSS value that did not work. Done when the command prints nothing.

4. **Look at every page** as a picture, such as with `pdftoppm -r 70 -png doc.pdf page`. Look for text that is cut or overlaps, columns that do not line up, a heading alone at the foot of a page, and a page that is mostly empty. For one page per row, look at the longest and the shortest row. Then compare the text of the file with the facts of step 1. Fix, render and look again. Done when a full look finds nothing.
