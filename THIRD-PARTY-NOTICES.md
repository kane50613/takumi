# Third-party notices

The native and WebAssembly packages contain code that other projects license under the terms below.

## Independent JPEG Group

`@takumi-rs/core`, `@takumi-rs/wasm`, and `@takumi-rs/cli` encode JPEG with a forward DCT derived from the Independent JPEG Group's libjpeg.

This software is based in part on the work of the Independent JPEG Group.

## Brotli

`@takumi-rs/core`, `@takumi-rs/wasm`, `takumi-pdf`, `takumi-paint`, and `@takumi-rs/cli` read WOFF2 fonts with the dictionary, word transforms and literal contexts of [Brotli](https://github.com/google/brotli), under the MIT License. [`takumi-core/LICENSE-BROTLI`](takumi-core/LICENSE-BROTLI) names the file and carries the license.

## Chromium and Skia

`@takumi-rs/core`, `@takumi-rs/wasm`, `takumi-pdf`, `takumi-paint`, and `@takumi-rs/cli` contain parts of `takumi-core` that follow algorithms from Chromium's Blink renderer and from Skia. [`takumi-core/LICENSE-CHROMIUM`](takumi-core/LICENSE-CHROMIUM) names each part and the notice its source carries.

## emoji-segmenter

`@takumi-rs/core`, `@takumi-rs/wasm`, `takumi-pdf`, `takumi-paint`, and `@takumi-rs/cli` split text into emoji and text runs with a rewrite of the grammar from [emoji-segmenter](https://github.com/google/emoji-segmenter), under the Apache License 2.0. [`takumi-core/LICENSE-EMOJI-SEGMENTER`](takumi-core/LICENSE-EMOJI-SEGMENTER) names the rewritten file and carries the license.

## filtra

`@takumi-rs/core`, `@takumi-rs/wasm`, `takumi-pdf`, `takumi-paint`, and `@takumi-rs/cli` blur with a port of the Gaussian blur from [filtra](https://github.com/LaurenzV/filtra), under the MIT License or the Apache License 2.0. [`takumi-core/LICENSE-FILTRA`](takumi-core/LICENSE-FILTRA) names the ported file and carries its notice.

## ICU

`@takumi-rs/core`, `@takumi-rs/wasm`, `takumi-pdf`, `takumi-paint`, and `@takumi-rs/cli` give removed bidi controls and trailing white space their levels as ICU does, under the Unicode License v3. [`takumi-core/LICENSE-ICU`](takumi-core/LICENSE-ICU) names the part and carries the license.

## krilla and subsetter

`takumi-pdf` and `@takumi-rs/cli` write PDF with a vendored copy of [krilla](https://github.com/LaurenzV/krilla) 0.8.2 and subset fonts with code based on [subsetter](https://github.com/typst/subsetter) 0.2.6, both under the MIT License or the Apache License 2.0. [`takumi-pdf/LICENSE-KRILLA`](takumi-pdf/LICENSE-KRILLA) and [`takumi-pdf/LICENSE-SUBSETTER`](takumi-pdf/LICENSE-SUBSETTER) carry their notices.

## Tailwind CSS

`@takumi-rs/core`, `@takumi-rs/wasm`, `takumi-pdf`, `takumi-paint`, and `@takumi-rs/cli` use utility declarations, theme values, keyframes, and the property order from [Tailwind CSS](https://github.com/tailwindlabs/tailwindcss), under the MIT License. [`takumi-core/LICENSE-TAILWIND`](takumi-core/LICENSE-TAILWIND) names the files and carries the license.

## Geist

`@takumi-rs/core`, `@takumi-rs/wasm`, `takumi-pdf`, `takumi-paint`, and `@takumi-rs/cli` embed the [Geist](https://github.com/vercel/geist-font) font, under the SIL Open Font License 1.1. [`takumi-cli/assets/Geist-OFL.txt`](takumi-cli/assets/Geist-OFL.txt) carries the license.

## ultrahtml

`@takumi-rs/helpers` bundles [ultrahtml](https://github.com/natemoo-re/ultrahtml) to parse HTML, under the MIT License. [`takumi-helpers/LICENSE-ULTRAHTML`](takumi-helpers/LICENSE-ULTRAHTML) carries its notice.
