# CLI design

This file sets the conventions every `takumi` command follows, so a new command reads like the old ones. They draw on the [Command Line Interface Guidelines](https://clig.dev/). When a change breaks one, change this file in the same PR.

## Commands

Rendering needs no subcommand. The output's extension, or `--format`, chooses the format:

```sh
takumi <input> -o card.png
takumi <input> -o promo.mp4
takumi <input> -o invoice.pdf
takumi paint <input>
```

A flag that the chosen format does not know is an error that names the format it belongs to, so no flag is accepted and then ignored. `FLAG_SCOPES` holds which format takes which flag. A new format is a new extension, never a new subcommand. Anything else takumi does becomes a top-level word without `.` or `/`, which an input always holds, so it can never collide with a file: `takumi paint` describes a page, `takumi upgrade` reinstalls takumi, `takumi completions` writes a shell's completion script, and measuring would be `takumi measure`. There is one word per action, so no `update` beside `upgrade`. An action that reaches the network or changes the install runs only when asked, and takes `-n`/`--dry-run` to print what it would do. Subcommands are never matched by prefix, so adding one cannot change what an existing abbreviation means.

## Arguments and flags

- The input is the one positional argument. Everything else is a flag, and every flag has a long form. Only `-o`, `-q`, `-h`, and `-V` have short ones.
- `-` means standard input for the input and standard output for `-o`. Writing to standard output needs `--format`, since there is no extension to read, unless a command writes text, as `takumi paint` does, which prints it without `-o`. A binary format is never written to a terminal.
- Flags shared by products come from one clap group each, flattened into every command that takes them: the input and its permissions (`--font`, `--css`, `--root`, `--allow-read`, `--allow-net`), the output (`-o`, `--list-resources`), and the viewport (`--width`, `--height`, `--dpr`) for images and `takumi paint`. An image `-o` pattern with one `%d` placeholder renders one paginated image per page.
- A value that CSS can express is written in CSS and parsed by takumi's own parser: `--page "A4 landscape"`, `--margin "20mm 15mm"`, `--background "#fafafa"`. A flag that sets what the document's CSS can also set is a default, and the document wins, as the document's `@page` rule wins over Chrome's print dialog.
- A file's metadata comes from the document's head: `<title>`, `<html lang>`, and `<meta>`. A flag for it, such as `--title` or `--creation-date`, names this one file and wins over the document. A flag is added only for what a head often lacks.
- A flag name says what it sets, in the words CSS or the output format uses: `--page` for the page size, `--pages` for the pages kept.

## Output and errors

- The rendered file goes to `-o`. Nothing else is written to standard output, except the list `--list-resources` prints, one resource per line with tab-separated fields. A flag that only reads, such as `--list-resources`, needs no `-o`.
- Warnings, errors, and the one-line completion summary (`wrote <path> (...)`, omitted with `-q` or `-o -`) go to standard error, with warnings as `warning: …` and errors as `error: …`. `-q` hides warnings and the summary. A warning names something the document asked for that the render went on without, prints once, and leaves the exit code alone unless `--deny-warnings` is set, which fails the command before it writes. An error says what failed and the flag or change that fixes it.
- `--log info` and `--log debug` print what a render does to standard error, as `[<time>] <stage>: …`. A stage is the last part of a `log` target such as `takumi::font`, and `info` holds one line per stage. A new step logs under an existing stage where one fits. Each `debug` line prints once.
- Exit codes: `0` when the file is written, `1` when rendering fails, and `2` for a usage error, including an output format takumi does not write. A file the sandbox denies is a warning like a missing one, and `--deny-warnings` turns it into `1`.

## Resources and trust

- Every file a document reaches goes through one `Sandbox`. See the README for the rules.
- A file named on the command line is trusted: the input, `--font`, `--css`, `--header`, `--footer`, and `--attach`. What those files reference is not—including `@import`, fonts, and images in a `--css` file—and goes through the sandbox like the document's own references.
- A new way to load resources comes as an explicit permission flag that is off by default, in the shape of `--allow-read` and `--allow-net`. An address on the command line is permission for the public network, never for local files.

## Changes

New behavior arrives as a new flag or subcommand. Changing what an existing flag does needs a deprecation warning for at least one release first, and that warning names the replacement.

## Animation and video

- Built-in animated formats (`.gif`, `.apng`) always animate. `.webp` stays a still image unless the user asks for movement with `--fps`, `--duration`, `--from`, or `--to`, so an animated page never turns into a clip by surprise.
- Every file output (stills, paged images, PDFs, streaming animations, and `ffmpeg` video) stages into a uniquely named temporary file created with `create_new` and removes it on failure so existing files stay intact. New outputs stage beside the target and rename atomically; existing paths (regular files, symlinks, devices, and FIFOs) stage in the system temporary directory with mode `0600` and copy into the open target on commit, preserving links, permissions, ownership, and special files at the cost of a non-atomic final overwrite. Video containers (`.mp4`, `.webm`, `.mov`) pipe raw frames into `ffmpeg` on `PATH` with `-f <container>` and `file:<path>` so missing extensions, colons, or leading dashes are never misread. Writing video to stdout is an error; stream APNG with `-o - --format apng` instead.
- Without `--duration`, `takumi` inspects CSS `@keyframes` and timed elements (`data-start` and `data-duration`) and uses the latest finite end, or one full cycle of an infinite animation. Timed elements live in layout only during their half-open `[start, end)` window and run a local clock from `0` at `start`. Still images, paged images, and PDFs default to the end of finite animations (stepping back 1 ms when a timed element sets the end so the last scene remains visible), aligning zero-delay infinite animations to the start of their cycle when their combined period LCM stays within 32-bit float millisecond precision (about 4.6 hours). `--at` overrides that moment without clamping.
- `--sheet [n]` renders a labeled contact sheet into a still raster image (`.png`, `.jpg`, `.webp`) using the same timeline flags.

## Planned

- `--json` on `--list-resources`, once a consumer needs more than the tab-separated fields.
