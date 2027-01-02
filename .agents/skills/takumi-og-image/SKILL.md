---
name: takumi-og-image
description: Use when rendering PNG, JPEG, WebP, SVG, or social cards with Takumi — via the `takumi` CLI for HTML/SVG files and URLs, or `takumi-js` (`render`, `renderAnimation`, `ImageResponse`) for per-request server routes, React `.tsx`, and animations.
---

# Takumi images and social cards

Takumi lays out templates the way Chromium does, without a headless browser. The docs are Markdown at `https://takumi.kane.tw/docs/<page>.md`, indexed at `https://takumi.kane.tw/llms.txt`.

## Choose the CLI or `takumi-js`

- **HTML file, SVG file, build script, or URL** -> use the `takumi` CLI (`takumi` or `bunx @takumi-rs/cli`). No package install or server code is needed:
  ```sh
  takumi card.html -o card.png --width 1200 --height 630 --dpr 2
  takumi film.html -o film.mp4   # @keyframes + data-start/data-duration scenes
  takumi icon.svg -o icon.png --width 512
  takumi report.html -o page-%d.png --dpr 2
  ```
  Pass `--font <file or dir>` for non-Latin or brand fonts, `--css <file or rules>` to override styles without editing the HTML, and `--deny-warnings` in CI. See [cli/images.md](https://takumi.kane.tw/docs/cli/images.md).
- **Per-request server route, React `.tsx`, or animated WebP/APNG/GIF** -> use `takumi-js` and follow the steps below.

## Steps for `takumi-js`

Read the page a step names before writing code, and leave out `// [!code ...]` annotations in its samples.

1. **Pick the entry.**
   - A route handler returns `new ImageResponse(node, options)` from `takumi-js/response`. Follow the framework's guide in [frameworks.md](https://takumi.kane.tw/docs/frameworks.md).
   - A script or server function awaits `render(node, options)` from `takumi-js`. For SVG, call `renderSvg(node, options)`, which returns a string.
   - An animated WebP, APNG, or GIF comes from `renderAnimation`. See [animation.md](https://takumi.kane.tw/docs/animation.md).

   Done when the code imports only from `takumi-js`, `takumi-js/response`, `takumi-js/node`, and, when passing `module`, `takumi-js/wasm-url`. `takumi-js` loads its own backend, so wasm init code or an `@takumi-rs/*` import is a deployment problem for `takumi-deploy`.

2. **Size the canvas and the root.** Pass `width` and `height` to every call, because an omitted dimension follows the content. Give the root `width: 100%` and `height: 100%`, or `tw="w-full h-full"`, since it otherwise lays out as a block as tall as its content. Done when every call passes both dimensions and the root fills them.

3. **Write the layout as CSS.** A `<div>` is a block, as in a browser. Add `display: flex` only to an element whose children sit in a row or use flex alignment. Style with `style`, `tw`, or the `css` option, as [styles.md](https://takumi.kane.tw/docs/styles.md) describes. To fit a headline to its box, use `text-fit` from [typography.md](https://takumi.kane.tw/docs/typography.md). Done when each `display: flex` lays out children that need it, and each headline that must fit its box uses `text-fit`.

4. **Load fonts once.** Define the `fonts` list as a module-level constant and pass it to every call. When the text goes beyond Latin, uses a brand or variable font, or contains emoji, follow `takumi-fonts`. Done when every font comes from that module-level list.

5. **Pass images by URL or key.** Takumi fetches remote `<img src>` and `background-image` URLs. Pass local bytes as `images: [{ src: "logo", data }]` and write `src="logo"`. When user input can reach a URL, set `images.allowUrl`, and keep `images.timeout` below the route's own time limit. [images.md](https://takumi.kane.tw/docs/images.md) covers both. Done when every image reaches the template as a URL or an `images` key, and every URL that user input reaches passes through `allowUrl`.

6. **Use the shared renderer.** `render` and `ImageResponse` share one renderer per process. Create a `Renderer` from `takumi-js/node` only to set its `cache` options, and then create it once at module level and pass it as `renderer`. Done when the code uses the shared renderer, or one module-level `Renderer` that sets `cache`.

7. **Handle errors on `ready`.** `ImageResponse` streams its body, so a `try`/`catch` around `new ImageResponse(...)` never sees a render error. Await `response.ready` to send a fallback, or pass `onError` to log, as [reference/image-response.md](https://takumi.kane.tw/docs/reference/image-response.md) shows. Done when every `ImageResponse` error path awaits `response.ready` or passes `onError`, and every `render`, `renderAnimation`, and `measure` call is awaited.

8. **Render it and look.** Run the command or request the route, save the output, and open the image. Done when every element shows at its intended size and position and every character draws. Otherwise follow `takumi-fonts` for missing characters and `takumi-debug` for the rest.
