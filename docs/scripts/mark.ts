// Draws the pictures the site shows of its own output.
import { join } from "node:path";
import { render } from "takumi-js";
import { draw } from "../app/components/home/mark";

const at = (file: string) => join(import.meta.dirname, "../public", file);

/** What the home page shows before its own renderer has loaded. */
await Bun.write(at("home/mark.png"), await draw(3, { width: 1200, height: 630 }));

/** What the first sample in the docs draws. */
await Bun.write(
  at("images/docs/hello.png"),
  await render(
    `<h1 tw="size-full m-0 flex items-center justify-center bg-amber-300 text-9xl">Hello</h1>`,
    { width: 1200, height: 630 },
  ),
);
