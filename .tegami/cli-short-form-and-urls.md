---
"takumi-cli": minor
"@takumi-rs/cli": minor
---

Remove the `takumi image` and `takumi pdf` subcommands and render directly at the root: `takumi <input> -o <output>`. The output file extension (or `--format`) picks PNG, JPEG, WebP, SVG, or PDF, and `takumi paint <input>` now writes to standard output when `-o` is omitted. Running the old `takumi image` or `takumi pdf` command prints a one-line error with the replacement command.

Also accept `http://` and `https://` URLs as input (drawing the HTML the server sends without running scripts), add `--allow-net` for local files, and warn instead of failing with exit code 3 when a document references a file outside its readable directories.
