import assert from "node:assert/strict";
import { container, text } from "@takumi-rs/helpers";
import { Renderer } from "@takumi-rs/wasm/node";
import "@takumi-rs/wasm/no-bundler";
import "@takumi-rs/wasm/wasm-url";

const png = await new Renderer().render(container({ children: [text("Hello")] }), {
  width: 200,
  height: 100,
});

assert.equal(Buffer.from(png).toString("latin1", 1, 4), "PNG");
