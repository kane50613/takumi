---
name: takumi
description: Render HTML, CSS, SVG, or a URL to PNG, JPEG, WebP, SVG, PDF, or per-page images with the takumi CLI without a browser (`takumi card.html -o card.png`), or choose between the CLI and `takumi-js`, `takumi-pdf`, and `takumi-paint` for server routes and React `.tsx`.
---

# Takumi

Use the `takumi` CLI first whenever the input is an HTML file, an SVG file, stdin HTML, or a URL. Run it with `takumi` if installed, or `bunx @takumi-rs/cli` / `npx @takumi-rs/cli@latest`. Use the JavaScript packages (`takumi-js`, `takumi-pdf`, `takumi-paint`) when rendering per-request inside a server route or from React `.tsx` components.

## Common CLI commands

```sh
takumi card.html -o card.png --width 1200 --height 630 --dpr 2
takumi icon.svg -o icon.png --width 512
takumi promo.html -o promo.mp4
takumi report.html -o report.pdf --page "A4" --margin 16mm --outline
takumi report.html -o page-%d.png --dpr 2
takumi https://example.com -o site.png --css ".cookie-banner{display:none!important}"
takumi paint card.html --width 1200 --height 630
```

- The output extension picks `png`, `jpg`/`jpeg`, `webp`, `svg`, `gif`, `apng`, `mp4`, `webm`, `mov`, or `pdf` (override with `--format`, required for `-o -`). Pass `--at <time>` to sample a frame, or `--sheet` for a contact sheet. Sequence multi-scene films in one HTML file with `data-start` and `data-duration` attributes.
- `-o page-%d.png` (or `%03d`, `.jpg`, `.webp`, `.svg`) renders one image per paginated sheet with `@page` boxes, `--header`, `--footer`, `--pages`, `--dpr`, `--quality`, and `--at`.
- `--font <file or dir>` registers a font file or every font in a folder (non-recursive). System fonts are never read, and the built-in Geist font covers Latin only.
- `--css <file or rules>` appends author CSS after every sheet on the page (values containing `{` are inline rules, all others are CSS files). Only the named file is read, so `@import` sheets, fonts, and images beside it need `--allow-read <dir>`. Use `!important` when overriding higher-specificity page rules.
- Tailwind works via `tw="p-4 bg-red-500"` instead of `class`.
- JavaScript is never executed. Remote URLs draw the HTML the server sends and warn if the body has `<script>` tags with no text or images.
- After writing a file, `takumi` prints one summary line to stderr (`wrote card.png (1200x630, 85.1 KB)`). Pass `-q` to silence it, or `--deny-warnings` to fail on any warning.

## When to open another skill

- **Images, social cards, OG routes, animations**: `takumi-og-image`
- **PDF documents, Markdown/CSV reports, paged layouts**: `takumi-documents`
- **Extra scripts, brand or variable fonts, CJK, emoji**: `takumi-fonts`
- **Layout mismatch, clipped text, ignored CSS**: `takumi-debug`
- **Runtime, bundler, native binding, or wasm load errors**: `takumi-deploy`
- **Migrating from satori, Puppeteer, Playwright, or `@react-pdf/renderer`**: `takumi-migrate`
- **Render speed, memory growth, or cache sizing**: `takumi-performance`

Docs are Markdown at `https://takumi.kane.tw/docs/cli.md` and `https://takumi.kane.tw/docs/cli/reference.md`.
