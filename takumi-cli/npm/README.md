# @takumi-rs/cli

`takumi` renders HTML with CSS, SVG, or a URL to PNG, JPEG, WebP, SVG, animations, video, PDF, or per-page images without a headless browser. See [`CSS.md`](https://github.com/kane50613/takumi/blob/master/CSS.md) or run `takumi css` for supported CSS properties.

```sh
npx @takumi-rs/cli card.html -o card.png --width 1200 --height 630
npx @takumi-rs/cli film.html -o film.mp4
npx @takumi-rs/cli invoice.html -o invoice.pdf
npx @takumi-rs/cli report.html -o page-%d.png
npx @takumi-rs/cli paint card.html   # what the render draws, as text
```

The package runs the prebuilt binary for macOS, Windows, or Linux on x64 and arm64, which an optional dependency installs. The [command line guide](https://takumi.kane.tw/docs/cli) covers every flag, and `takumi --help` prints a one-screen summary.
