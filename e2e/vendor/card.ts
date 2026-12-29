import { render } from "takumi-js";
import { readFileSync } from "node:fs";

await render("<main>June <strong>28</strong></main>", {
  width: 160,
  height: 64,
  css: "main { color: teal; font-size: 32px }",
  fonts: [{ name: "Example", data: readFileSync("example.ttf") }],
});
