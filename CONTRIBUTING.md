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

- Rust 1.101 or newer
- Bun 1.5
- The `wasm32-unknown-unknown` target, for the WebAssembly binding. Install it with `rustup target add wasm32-unknown-unknown`
- [`wasm-pack`](https://rustwasm.github.io/wasm-pack/installer/), for building the WebAssembly packages. CI pins version 0.15.2.

Install the workspace dependencies:

```bash
bun install
```

The install also sets up `lefthook` through the root `postinstall` script.

Create a feature branch before making changes. Keep the branch focused on one logical change.

## Code style

### Browser behavior

Takumi renders HTML and CSS the way Chrome does. Chrome's behavior comes first, ahead of the specification and of what seems mathematically right.

- Before changing layout, text, paint, or CSS parsing, read the Blink, Skia, or HarfBuzz function that decides the result at [Chromium Code Search](https://source.chromium.org/chromium/chromium/src/).
- Name that function, a specification section, or a result measured in Chrome in the pull request.
- Fix the rule that produced the wrong output. Do not add a case for one fixture.
- Apply a fix to every output it concerns: raster, SVG, and PDF, and both writing directions.
- State where an approximation differs from Chrome.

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

- Put the TypeScript declarations in `takumi-wasm/bindings/src/dts-header.d.ts`.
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

### Tailwind tables

After updating `tailwindcss`, run `bun scripts/tailwind-table.mts`, review what it changed in `takumi-core/src/style/tw/`, and commit that with the update. CI runs it with `--check`.

### Focused test commands

Run commands for the affected crate or package. A whole-workspace build is slow.

| Change                                | Command                                               |
| ------------------------------------- | ----------------------------------------------------- |
| Umbrella Rust crate or render goldens | `cargo test -p takumi`                                |
| Rust engine crate                     | `cargo test -p takumi-core`                           |
| Helpers package                       | `(cd takumi-helpers && bun test --silent)`            |
| Native binding package                | `(cd takumi-napi && bun test --silent)`               |
| WebAssembly binding package           | `(cd takumi-wasm && bun test --silent)`               |
| JavaScript package                    | `(cd takumi-js && bun test --silent)`                 |
| PDF Rust crate                        | `cargo test -p takumi-pdf`                            |
| PDF package                           | `(cd takumi-pdf-js && bun test --silent)`             |
| Paint package                         | `(cd takumi-paint && bun test --silent)`              |
| Docs                                  | `(cd docs && bun test app/playground tests --silent)` |

The PDF and paint package tests load the built WebAssembly module and the built helpers. Build both first, as shown in [Focused build commands](#focused-build-commands).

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
cargo clippy --locked --target wasm32-unknown-unknown -p takumi-wasm -p takumi-pdf-wasm -p takumi-paint-wasm -- -D warnings
cargo clippy --locked --target wasm32-unknown-unknown -p takumi-paint-wasm -- -D warnings
cargo test --locked -- --skip wpt_reftests
```

The second wasm Clippy pass checks `takumi-paint-wasm` alone, so features that other wasm crates enable cannot hide its errors. The WPT reftests run in their own job. CI also checks the published crate READMEs, as described in [Rust crate READMEs](#rust-crate-readmes).

A fresh cache can make Clippy skip an unchanged crate. Touch that crate's existing `src/lib.rs` before the Clippy command. The full flags cover feature-gated code and every target.

### Binding checks

Check changed bindings locally:

```bash
cargo check -p takumi-napi
cargo check -p takumi-wasm --target wasm32-unknown-unknown
```

### Focused build commands

Build only the packages affected by the change:

| Package             | Command                                          |
| ------------------- | ------------------------------------------------ |
| Helpers             | `bun run --filter ./takumi-helpers build`        |
| WebAssembly binding | `bun run --filter ./takumi-wasm build:debug`     |
| Image response      | `bun run --filter ./takumi-image-response build` |
| PDF package         | `bun run --filter ./takumi-pdf-js build`         |
| Paint package       | `bun run --filter ./takumi-paint build`          |

The WebAssembly builds require `wasm-pack`. The PDF and paint packages have only a release build.

### Docs playground builds

The docs playground reads build output instead of package source.

| Source change                                         | Build command                                |
| ----------------------------------------------------- | -------------------------------------------- |
| `takumi-helpers/src`                                  | `bun run --filter ./takumi-helpers build`    |
| Rust rendering engine used by the WebAssembly binding | `bun run --filter ./takumi-wasm build:debug` |

## Goldens and fixtures

### Golden change policy

A change to rendered or serialized output includes its regenerated golden in the same pull request. Inspect every generated golden before committing it.

A pure refactor keeps every golden byte for byte. Put a behavior change in its own pull request.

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

Measure binary size through the shipped pipeline:

- Build the release WebAssembly package. Its build script runs `wasm-opt` from binaryen [`version_134`](https://github.com/WebAssembly/binaryen/releases/tag/version_134.a), which must be on `PATH`.
- For `takumi-wasm` and `takumi-pdf-js`, measure the file in `pkg` after the build finishes. After `wasm-opt`, the build groups similar functions and renumbers local variables so gzip and Brotli can reuse more of the code. Binaryen then validates the rewritten module.
- Compress the resulting `.wasm` file with `gzip -9` and Brotli at quality 11. The second needs the `brotli` command line tool.
- Report the size difference. Do not report only the absolute size.

For `takumi-wasm`, use:

```bash
set -o pipefail
bun run --filter ./takumi-wasm build
gzip -9 -c takumi-wasm/pkg/takumi_wasm_bg.wasm | wc -c
brotli -q 11 -c takumi-wasm/pkg/takumi_wasm_bg.wasm | wc -c
```

## Documentation and changelogs

### Writing and editing

Start with the task the reader needs to complete. Keep README files focused on purpose, installation, a working example, and links to detailed guides. Maintain each API contract or benchmark in one place and link to it from other pages.

Use short, descriptive headings and page-specific descriptions. Keep prerequisites before commands, and name the expected output. Follow [How to write good docs](https://www.fuma-nama.dev/blog/good-docs) for simple language, examples, and page organization.

Add a code block `title` when it identifies the file to edit or clarifies the task. Omit it for self-explanatory commands such as `npm install`, or when it only repeats the nearby heading. Use `twoslash` for complete TypeScript examples and `[!code highlight]` to draw attention to the relevant lines. Keep migration diffs on `[!code ++]` and `[!code --]`. Define sample inputs or explain where they come from. GitHub READMEs should use plain fenced code and nearby file labels because GitHub does not render these annotations.

For discovery, use the terms readers search for naturally in titles, introductions, and links. [Google's SEO guide](https://developers.google.com/search/docs/fundamentals/seo-starter-guide) recommends useful content and descriptive links, and warns against keyword stuffing. [GitHub repository search](https://docs.github.com/en/search-github/searching-on-github/searching-for-repositories) supports searching names, descriptions, topics, and READMEs.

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

Write the heading as what the user gets, such as "`registerFont` rejects data that is not a font". Under it, say who is affected and what they see. Leave out internal modules, private types, and algorithms, and put the reasoning for the change in the commit body or pull request.

- List every package whose output, API, or errors change.
- Show a change to what a user writes or gets back in a code block, with `// Before` and `// After`. A rendering fix may go without one.
- Give a deprecation or breaking change of a released API a `#### Migration` section with the replacement as a `diff` block.
- Leave out refactors, tests, CI, and docs.

The frontmatter lists the affected packages under `packages`. A bare `takumi` names the `takumi` crate, which bumps the whole release group:

```md
---
packages:
  "takumi": patch
---

# `overflow: hidden` clips at the padding box

`overflow: hidden` clips children at the padding box instead of the border box.
```

See the [changelog format docs](https://tegami.fuma-nama.dev/changelog) for the frontmatter and headings.

### Agent skills

The skills in `.agents/skills` are for people who use Takumi. They install them with `npx skills add kane50613/takumi`, so a skill holds nothing about working on this repository. Rules for contributors, and for agents that work here, belong in this file.

`bun run lint` checks each skill's front matter, links, and package names.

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
