// Renders the host-deflate documents on the WebAssembly binding and prints them as JSON, in a
// process of its own, since other takumi-js tests replace `@takumi-rs/wasm` with a mock.
import { Renderer } from "@takumi-rs/wasm/node";
import { animation, documents, gradient, optionsOf, size, withImages } from "./deflate-documents";

const renderer = new Renderer();
const base64 = (bytes: Uint8Array) => Buffer.from(bytes).toString("base64");
const png: Record<string, string> = {};

for (const { name, html } of documents) {
  png[name] = base64(await renderer.render(html, optionsOf("png")));
}

console.log(
  JSON.stringify({
    png,
    ico: base64(await renderer.render(gradient, optionsOf("ico", 64))),
    apng: base64(await renderer.renderAnimation(animation)),
    svg: await renderer.renderSvg(withImages, size),
  }),
);
renderer.free();
