# Contributing to Takumi

## Contents

- [Ways to contribute](#ways-to-contribute)
- [Local setup](#local-setup)
- [Code style](#code-style)
- [Local validation](#local-validation)
- [Goldens and fixtures](#goldens-and-fixtures)
- [Performance changes](#performance-changes)
- [Documentation and changelogs](#documentation-and-changelogs)
- [Pull requests](#pull-requests)
- [Release commands](#release-commands)
- [Code of Conduct](#code-of-conduct)

## Ways to contribute

- Report bugs with the [Bug Report template](https://github.com/kane50613/takumi/issues/new/choose).
- Propose enhancements with the [Feature Request template](https://github.com/kane50613/takumi/issues/new/choose).
- Ask usage questions via the [Question template](https://github.com/kane50613/takumi/issues/new/choose).
- Improve docs, examples, tests, and fixture coverage.

## Local setup

Install these prerequisites:

- Rust 1.91 or newer
- Bun 1.4
- The `wasm32-unknown-unknown` target, for the WebAssembly binding. Install it with `rustup target add wasm32-unknown-unknown`
- [`wasm-pack`](https://rustwasm.github.io/wasm-pack/installer/), for building the WebAssembly packages. CI pins version 0.15.0.

Install the workspace dependencies:

```bash
bun install
```

The install also sets up `lefthook` through the root `postinstall` script.

Create a feature branch before making changes. Keep the branch focused on one logical change.

## Code style

### Rust comments and documentation

Code has no comment by default. Add a comment only for one of these reasons:

- Link to an external reference.
- Mark incomplete work with a TODO.
- State an invariant that the code cannot show.

Put the reason for a change in the commit message. Do not put it in a code comment.

A doc comment is one line that says what the item is. Delete a doc comment that only repeats the name or signature. Use more than one line only to cite an external specification or another implementation.

### Rust paths and expressions

- Import a path with `use` at the top of the file. Do not use a fully qualified path in an expression, even for one call.
- Give `format!` and related macros inline named arguments. Do not use positional `{}` placeholders followed by a trailing argument list.
- Use `if` and `else` for a boolean condition. Do not `match` on a boolean.
- Replace a repeatable value with a named constant. Do not hide it in a helper function or repeat the expression.

### Rust functions and modules

- Make a free function a method when its first parameter is a type the project owns.
- Make a builder or parser an associated function on the type it creates.
- Keep stateless recursive descent parser functions free.
- Name a module file after a domain noun. Its contents should be clear from its name, such as `page.rs`.
- Extract an inline helper closure into a named top-level function.
- Reuse an existing helper. Do not add a second copy.

### Cargo dependencies

Put dependency versions in `[workspace.dependencies]` in the root `Cargo.toml`.

A member inherits the dependency and adds features when needed:

```toml
[dependencies.serde]
workspace = true
features = ["rc"]
```

Do not repeat the version in a member. Use a `[dependencies.<name>]` block when an entry needs more than a bare version string. Do not use an inline table.

### Rust public APIs

- Lower an internal item to `pub(crate)` instead of hiding it with `#[doc(hidden)]`.
- Put a cross-crate internal API in its own named module.
- Add `#[non_exhaustive]` to public value types.

### WebAssembly binding APIs

A TypeScript-facing WebAssembly signature does not expose `JsValue` or `js_sys::Object`.

Follow the pattern in `takumi-wasm`:

- Put the TypeScript declarations in `takumi-wasm/src/dts-header.d.ts`.
- Include that file from a `#[wasm_bindgen(typescript_custom_section)]` item.
- Declare extern types with `#[wasm_bindgen(typescript_type = "...")]`.
- Add `unchecked_return_type` to bindings that return bytes.

The WebAssembly bindings keep registered fonts in `FontStore` from `takumi-bindings-common`. Its methods take `&self`, and no borrow outlives a call, so a call that traps leaves the store usable. Keep binding methods on `&self`. `takumi-napi` keeps fonts in an `ArcSwap` and the font cache in a `Mutex`.

### TypeScript type safety

Fix the cause of every type error. Do not silence the checker with any of these changes:

- A non-null assertion
- An `as` assertion used to dodge an error
- `as any`
- `@ts-ignore`
- `@ts-expect-error`
- A looser `tsconfig`

### Cache ownership and shared state

Prefer instance-owned mutable state. A shared default needs an explicit lifetime and isolation boundary. Immutable static data does not need an instance owner.

- Keep cache keys, admission, eviction, and failure cleanup with the owner. Group by resource and lifetime, not by storage type.
- Include every dependency in the key, or keep those dependencies immutable for the cache's lifetime.
- Key loaded data by its content or a caller-supplied key, so the same bytes loaded twice share one entry.
- Bound long-lived retained data. Label approximate size accounting. A cache budget is not a process-memory limit.
- Evict the unit that was admitted, such as one font file, so a group that keeps gaining entries cannot outgrow its budget.
- Release locks and borrows before expensive work or caller callbacks. Share in-flight work only when request policies allow it.
- Remove failed promises without deleting newer replacements. Test concurrent misses, retries, eviction, and independent owners.
- Keep cancellation and authorization scoped to the caller. A URL-only key does not establish a shared trust boundary.

### Cache configuration

Callers configure caches by layer. One layer is the memory a renderer keeps, and the other is the store that holds downloaded bytes. Callers should not need to know which internal cache holds each kind of data. Follow these rules when you add or change a cache option:

- Give each layer one byte budget, and accept a budget for one kind of data only as an override for a measured need.
- Make a budget a real bound with one documented meaning for `0`, and protect the entries a render is using with a lease instead of an exception to the budget.
- Route every download through one store interface keyed by URL, and leave eviction from that store to the store.
- Give every default a bound, including the default store.
- Use one cache policy vocabulary for every layer and every kind of resource.
- Apply a configuration change to the caches that already exist, or reject it with an error instead of ignoring it.
- Name a limit with its unit, such as `maxBytes`, and report usage, hits, misses, and evictions under the same keys the configuration uses.

Document each layer by where it lives, who shares it, and when its entries go away. Say which memory a budget does not count.

### Library design

- Keep internal representations private. Preserve public signatures and import paths during refactors.
- Add configuration only for a concrete caller need that automatic behavior cannot satisfy.
- Keep constructors free of hidden network requests. Load resources explicitly or when an operation needs them.
- Use methods for operations with an owner and functions for stateless transformations. Avoid wrapper types that add no invariant or lifecycle.
- Measure abstractions on hot paths and check their effect on shipped binary size before adding dependencies.

### API naming and parameters

These rules cover every public API in `takumi-js`, the bindings, and the `takumi` crate. They follow the [W3C TAG Web Platform Design Principles](https://w3ctag.github.io/design-principles/), the [Deno style guide](https://docs.deno.com/runtime/contributing/style_guide/), and the [Rust API Guidelines](https://rust-lang.github.io/api-guidelines/). Where these sources disagree, follow the web platform, since takumi's users already write JSX, HTML, and CSS. Where the web platform has no answer, follow the libraries web developers already use, such as React and the unified ecosystem's [hast](https://github.com/syntax-tree/hast).

#### Packages and entries

- Give a package one import path. Pick the backend with export conditions in `package.json`, not with a subpath, so a caller imports `takumi-js` on every runtime. Keep the conditions few and unambiguous. `workerd` and `browser` pick WebAssembly, and everything else picks the native addon. A caller who needs the other backend sets the condition in their bundler or runtime.
- Keep a separate output, such as PDF or paint, behind a dynamic import inside its function, and keep the package `"sideEffects": false`, so a bundle that never calls that function leaves its code out.

#### Names

- Give one concept one name in every package and in both languages, apart from casing. `CacheMode` is `CacheMode` in Rust and TypeScript, and the content a render takes is `RenderInput` in every function of `takumi-js`.
- Use the web platform's name for a web concept, such as a CSS property, an HTML element or attribute, `signal` for an `AbortSignal`, and `fetch` for a fetch function.
- Name the fields of an element tree after the DOM, as hast does: `tagName` in lowercase, `attributes`, and `children`, which holds both elements and text.
- Name a thing for what it does, not for how takumi implements it. Keep `wasm`, `napi`, and crate names out of option names.
- Start the name of a function that acts with its verb. `render` writes an image or SVG, `renderPdf` writes a PDF, `measure` returns a size, and `paint` returns a paint tree.
- Name a function that converts another input into an element tree `from<Input>`, as `fromJsx`, `fromHtml`, and `fromV2Node` are. hast names its HTML reader `fromHtml` the same way.
- Name a function that builds a value for the caller to pass back after that value, as `googleFonts()` and `defaultFallbacks()` are.
- Write initialisms as words in camelCase and PascalCase, as in `fromHtml`, `fontFromUrl`, and `SvgOptions`. The DOM writes them in capitals, but the libraries closest to takumi, such as sharp, resvg-js, unified, and Vite, write them as words. Keep a DOM name as the DOM spells it, such as `innerHTML`.
- Name a boolean option so that its default is `false` and its name is affirmative, as `once` and `passive` are in the DOM. Do not prefix an option with `is`. A method that asks a question about its receiver does take `is`.
- Use kebab-case strings for enumerated values, as CSS keywords are, such as `"ordered-bayer"`. Use an object for a set of flags, not a bitmask.
- Measure lengths in CSS pixels and time in milliseconds, and leave the unit out of the name, as in `timeout` and `duration`.

#### Parameters

- Take at most two required arguments, then one optional options object. Put the content first and the options last, so `render(input, options)`, `measure(input, options)`, and `renderAnimation(scenes, options)` read the same way.
- Put every optional parameter in the options object. Do not add a positional boolean.
- Name an options type `<Function>Options`, and share one type between functions that take the same options. A constructor's options type is named after its class, such as `RendererOptions`.
- Take cancellation as `signal`. Name a callback `on<Event>`, and pass it one object, as `onWarning` receives a warning.

#### Results and errors

- Resolve to the result most callers need, such as the bytes of a render or the size from a measure. With `report: true`, resolve to `{ output, warnings, timings }` plus the facts of that render, such as a PDF's page count. sharp's [`resolveWithObject`](https://sharp.pixelplumbing.com/api-output) sets this precedent.
- Change a return type only through an option TypeScript can narrow, such as `format` and `report`. Declare one overload per return type, as `ReadableStream.getReader({ mode: "byob" })` returns a different reader for its `mode`. When the behavior differs beyond the return type, add a separate function instead.
- Return a `Promise` from any function that can fetch or render. Add a synchronous variant only for a caller that cannot await.
- Throw a `TakumiError` whose `code` is a kebab-case string. Give each warning a `code` the same way.
- Build a resource the caller owns with a constructor, such as `new Renderer(options)`, as the W3C TAG's [Classes should have constructors when possible](https://w3ctag.github.io/design-principles/#constructors) says. The constructor does no I/O and leaves loading to the first call that needs it, so a caller can build the resource where I/O is not allowed, such as a Worker's global scope. Give the class `dispose()` and `Symbol.dispose`, and bind its methods so a caller can pass one on alone.

#### Rust names

Rust APIs follow the Rust API Guidelines, including these:

- Conversions use `as_`, `to_`, and `into_` (C-CONV), and getters leave out `get_` (C-GETTER).
- An argument carries its meaning in its type, not in a `bool` or an `Option` (C-CUSTOM-TYPE). A value with many optional fields has a builder (C-BUILDER).
- A constructor is an associated function named `new` or `from_*` (C-CTOR). A function with a clear receiver is a method (C-METHOD).
- An error type implements `std::error::Error`, `Send`, and `Sync` (C-GOOD-ERR).

## Local validation

### Formatting and linting

Format Rust and check JavaScript and TypeScript:

```bash
cargo fmt --all
bun run lint
```

Apply JavaScript and TypeScript fixes when needed:

```bash
bun run lint:fix
```

### Focused test commands

Run commands for the affected crate or package. A whole-workspace build is slow and is rarely useful twice.

| Change                                | Command                                               |
| ------------------------------------- | ----------------------------------------------------- |
| Umbrella Rust crate or render goldens | `cargo test -p takumi`                                |
| Rust engine crate                     | `cargo test -p takumi-core`                           |
| Shared binding code                   | `(cd takumi-bindings-js && bun test --silent)`        |
| Native binding package                | `(cd takumi-napi && bun test --silent)`               |
| WebAssembly binding package           | `(cd takumi-wasm && bun test --silent)`               |
| JavaScript package                    | `(cd takumi-js && bun test --silent)`                 |
| PDF Rust crate                        | `cargo test -p takumi-pdf`                            |
| Docs                                  | `(cd docs && bun test app/playground tests --silent)` |

The `takumi-js` tests for `takumi-js/wasm/pdf` and `takumi-js/paint` load the built WebAssembly module. Build it first, as shown in [Focused build commands](#focused-build-commands). `TAKUMI_PDF_NATIVE=1` runs the PDF tests on the native addon instead.

Run all package tests only when a change crosses package boundaries:

```bash
bun run test
```

Run all Rust tests only when a change crosses crate boundaries:

```bash
CARGO_PROFILE_TEST_STRIP=debuginfo cargo test -q
```

Do not accept a loose output pattern as proof that a test failed. The pattern `failed. [1-9]` misses output such as `test result: FAILED. 0 passed; 1 failed`. Match `FAILED|panicked`, or read the end of the output.

### Rust CI gates

CI runs these Rust gates:

```bash
cargo fmt --all -- --check
cargo machete
cargo deny --locked check bans sources
cargo clippy --locked --all-targets --all-features -- -D warnings
cargo clippy --locked --target wasm32-unknown-unknown -p takumi-wasm -- -D warnings
cargo clippy --locked --target wasm32-unknown-unknown -p takumi-wasm --no-default-features --features raster -- -D warnings
cargo test --locked -- --skip wpt_reftests
```

The second wasm Clippy pass checks the image-only build, so the `svg`, `pdf`, and `paint` features cannot hide its errors. The WPT reftests run in their own job. CI also checks the published crate READMEs, as described in [Rust crate READMEs](#rust-crate-readmes).

A fresh cache can make Clippy skip an unchanged crate. Touch that crate's existing `src/lib.rs` before the Clippy command. The full flags cover feature-gated code and every target.

### Binding checks

Check changed bindings locally:

```bash
cargo check -p takumi-napi
cargo check -p takumi-wasm --target wasm32-unknown-unknown
```

### Focused build commands

Build only the packages affected by the change:

| Package                             | Command                                                              |
| ----------------------------------- | -------------------------------------------------------------------- |
| Google Fonts types                  | `bun run --filter ./takumi-bindings-js catalog`                      |
| WebAssembly binding for development | `bun run --filter ./takumi-wasm build:debug`                         |
| WebAssembly release                 | `rustup run nightly-2026-08-05 bun run --filter ./takumi-wasm build` |

Run `catalog` once before you type-check or build a binding. It downloads the Google Fonts catalog that the `googleFonts` types in `takumi-bindings-js` read.

Both WebAssembly builds need `wasm-pack`. The debug build leaves the module whole. The release build needs the [Binaryen version CI installs](.github/actions/setup-binaryen/action.yml) with `wasm-opt` and `wasm-split` on your `PATH`. Install the Rust toolchain with `rustup toolchain install nightly-2026-08-05 --component rust-src --target wasm32-unknown-unknown`.

[The release script](scripts/wasm-build.mts) sets the compiler flags for local and CI builds. [The release profile](takumi-wasm/release.toml) sets the optimization level for each crate, and [the chunk rules](takumi-wasm/chunks.json) select which functions load on the first image, SVG, PDF, or paint render.

### Docs playground builds

The docs playground reads build output instead of package source. On a fresh checkout, run `bun run --filter ./takumi-wasm build:debug` once first: `build:js` bundles the WebAssembly module it builds into `takumi-wasm/pkg`.

| Source change                                         | Build command                                                                        |
| ----------------------------------------------------- | ------------------------------------------------------------------------------------ |
| `takumi-bindings-js/src`                              | `bun run --filter ./takumi-wasm build:js`, then `bun run --filter ./takumi-js build` |
| Rust rendering engine used by the WebAssembly binding | `bun run --filter ./takumi-wasm build:debug`                                         |

## Goldens and fixtures

### Golden change policy

A change to rendered or serialized output includes its regenerated golden in the same pull request. Inspect every generated golden before committing it.

A pure refactor keeps every golden byte for byte. Put a behavior change in its own pull request. Do not fold one into a refactor.

Prove a behavior change with a differential run:

- Simulate the old behavior.
- Confirm that the old-behavior build compiled and ran.
- Confirm that it regenerated the output.
- Compare the old and new output.

A result with no changed output counts only after all four checks.

### Render fixture sources

Render fixture sources are HTML files in `takumi/tests/fixtures-html`. The `html_fixtures` test writes `.webp` and `.svg` goldens to `takumi/tests/fixtures-generated`.

The harness reads only these parts of each HTML file:

- The inline `<style>` block
- The contents of `<body>`
- The inline `width` and `height` on `<body>`

The harness parses the body without element presets. A fixture that tests them, such as one with form controls, opts in with `<meta name="takumi-presets" content="chromium" />` in its `<head>`.

The linked `takumi/tests/shared.css` supports browser comparison. It loads the fixture fonts and matches renderer defaults such as `box-sizing: border-box` and a body margin of zero.

Add or change a render fixture like this:

- Add or edit an HTML file in `takumi/tests/fixtures-html`.
- Put fixture CSS in the inline `<style>` block.
- Set the viewport with inline `width` and `height` values on `<body>`.
- Run `cargo test -p takumi`.
- Review the changed files in `takumi/tests/fixtures-generated`.
- Open the HTML in a browser and compare the reference render.
- Include every intentional golden change in the pull request.

The render goldens belong to the umbrella `takumi` crate. Tests for lower crates do not regenerate them.

Do not make unrelated formatting changes in `takumi/tests/fixtures-html`. Whitespace is fixture input. `.oxfmtrc.json` applies strict HTML whitespace handling to this directory.

Fixtures that animate or assert on pixels or measured layout stay as Rust tests in `takumi/tests/fixtures`.

CI fails when test execution changes a generated file that is not included in the pull request.

### Web platform tests

The `wpt_reftests` test runs the CSS reftests from the [web-platform-tests](https://web-platform-tests.org/writing-tests/reftests.html) that `scripts/wpt-checkout.sh` checks out into `target/wpt`. `takumi/tests/wpt-checkout.txt` holds the revision and the paths it checks out. `takumi/tests/wpt-reftests.txt` lists the tests expected to pass as rules, one a line: `css/css-text/white-space/` covers every test in that directory, a leading `!` expects failures instead, and the most specific rule for a test decides. The test fails when an expected pass stops passing.

- Run `sh scripts/wpt-checkout.sh` once. Without a checkout, the test does nothing. A checkout belongs to one branch's `wpt-checkout.txt`. When `WPT_ROOT` points at another worktree's checkout, the test panics if its revision or paths differ, because extra directories there would pass tests that CI cannot find. Rerun the script with the same `WPT_ROOT` to bring it in line. CI runs the suite in its own `WPT reftests` job, under the `wpt` profile: release optimization without the shipped binary's fat LTO, which would take most of a run.
- Before pushing, run only the tests a change touches with `WPT=<path fragment> cargo test --profile wpt -p takumi --test wpt_reftests -- --nocapture`. Separate several fragments with commas.
- To see why tests fail, run `WPT=<path fragment> WPT_VERBOSE=1 WPT_DUMP=/tmp/wpt cargo test --profile wpt -p takumi --test wpt_reftests -- --nocapture`. `WPT_DUMP` writes each failing test's rendering and its reference's as PNG.
- When a change makes more tests pass, CI lists them in the Rust Test job's summary and uploads the new list as the `wpt-reftests` artifact. Commit it with `gh run download <run> -n wpt-reftests -D takumi/tests`, or run the test with `WPT_UPDATE=1`.

### Platform-specific goldens

- WebP goldens are canonical on Linux.
- Some WebP fixtures differ on macOS because the platform math library produces different floating-point results. Let CI regenerate those fixtures.
- PDF fixtures in `takumi-pdf/tests/fixtures-generated` are byte identical on Linux and macOS.

## Performance changes

The full JavaScript benchmark is the gate for a performance change:

```bash
bun run --filter ./takumi-napi bench
```

Do not use one native micro-benchmark as the gate. Measure a WebAssembly change in WebAssembly. Native results do not carry over.

To compare WebAssembly sizes, install the [release build tools](#focused-build-commands), `gzip`, and `brotli`. Run these commands on each revision:

```bash
rustup run nightly-2026-08-05 bun run --filter ./takumi-wasm build
bun run --filter ./takumi-wasm size
```

Report the difference for the core and the full package. The [size report](scripts/wasm-size.mts) measures each published module in bytes before compression, with `gzip -9` and with `brotli -q 11`. CI uses the same report and checks the raw size of each module against the base branch.

## Documentation and changelogs

### Writing and editing

Start with the task the reader needs to complete. Keep README files focused on purpose, installation, a working example, and links to detailed guides. Maintain each API contract or benchmark in one place and link to it from other pages.

Use short, descriptive headings and page-specific descriptions. Keep prerequisites before commands, and name the expected output. Follow [How to write good docs](https://www.fuma-nama.dev/blog/good-docs) for simple language, examples, and page organization.

Add a code block `title` when it identifies the file to edit or clarifies the task. Omit it for self-explanatory commands such as `npm install`, or when it only repeats the nearby heading. Use `twoslash` for complete TypeScript examples and `[!code highlight]` to draw attention to the relevant lines. Keep migration diffs on `[!code ++]` and `[!code --]`. Define sample inputs or explain where they come from. GitHub READMEs should use plain fenced code and nearby file labels because GitHub does not render these annotations.

For discovery, use the terms readers search for naturally in titles, introductions, and links. [Google's SEO guide](https://developers.google.com/search/docs/fundamentals/seo-starter-guide) recommends useful content and descriptive links, and warns against keyword stuffing. [GitHub repository search](https://docs.github.com/en/search-github/searching-on-github/searching-for-repositories) supports searching names, descriptions, topics, and READMEs. Neither source establishes a formula for GitHub Trending placement.

The [Satori README](https://github.com/vercel/satori#readme) introduces its input and output before detailing CSS limitations. The [react-pdf README](https://github.com/diegomura/react-pdf#readme) distinguishes creating PDFs from viewing them, then shows installation and rendering. Use those structural ideas without copying their claims or wording.

See the [docs workspace README](./docs/README.md) for editing and validation commands. Documentation-only changes do not need a Tegami entry. Do not edit generated changelogs by hand.

### External behavior and public APIs

A change to external behavior or a public API includes both of these updates:

- The relevant file in `docs/content/docs/*.mdx`
- A changelog file in `.tegami/*.md`

Create the changelog file with:

```bash
bun run tegami
```

Select the affected packages and the `patch`, `minor`, or `major` release type.

Write the heading as one imperative sentence that names the user-visible change. Under it, describe the new behavior in a short paragraph when the heading alone does not explain it. Put the reasoning for the change in the commit body or pull request.

The frontmatter lists the affected packages under `packages`. A bare `takumi` names the `takumi` crate, which bumps the whole release group:

```md
---
packages:
  "takumi": patch
---

# Clip overflow at the padding box

`overflow: hidden` clips children at the padding box instead of the border box.
```

See the [changelog format docs](https://tegami.fuma-nama.dev/changelog) for the frontmatter and headings.

### Rust crate READMEs

Each published crate's `README.md` is generated from the `//!` doc comment at the top of its `src/lib.rs`. Edit the doc comment, not the README. CI checks every published crate with `cargo rdme --check`.

The `lefthook` pre-commit hook regenerates these READMEs. To regenerate one by hand, run `cargo rdme` from the crate's directory:

```bash
cd takumi
cargo rdme
```

Include the regenerated README in the same pull request. Crates with `publish = false`, such as `takumi-pdf`, keep a hand-written README.

## Pull requests

### Pull request scope

- Name the user-visible outcome in the title. Prefer `Support display: table` to `Lay out tables on the grid algorithm`.
- Keep one logical change in each pull request.
- Split multi-part work into a stack. Give reviewers one layer per pull request.
- Keep behavior changes separate from refactors.

### Push safety

Check the current branch before pushing:

```bash
git branch --show-current
```

Push with an explicit remote and branch:

```bash
git push origin "$(git branch --show-current)"
```

Do not push another commit to a pull request after auto-merge is armed. The squash can land first and leave the new commit behind on the branch.

### Pull request checklist

- Rust code is formatted with `cargo fmt --all`.
- `bun run lint` passes.
- Tests for affected crates and packages pass.
- Clippy covers all targets and all features.
- Fixture changes are intentional and reviewed.
- Pure refactors leave goldens unchanged.
- User-visible changes include docs and a changelog entry.
- Generated files checked by CI are included.
- The pull request contains one logical change or one layer of a stack.

## Release commands

Maintainers and CI handle release and version commands through Tegami:

```bash
bun tegami ci
```

Feature pull requests do not need this command.

## Code of Conduct

By participating, you agree to the [Code of Conduct](./CODE_OF_CONDUCT.md).
