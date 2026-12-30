import assert from "node:assert/strict";
import { createServer } from "node:http";
import {
  container,
  googleFonts,
  image,
  prepareImages,
  subsetFonts,
  text,
} from "@takumi-rs/helpers";
import { extractEmojis } from "@takumi-rs/helpers/emoji";
import { fromHtml } from "@takumi-rs/helpers/html";
import { fromJsx } from "@takumi-rs/helpers/jsx";
import "@takumi-rs/helpers/renderer";
import { createElement } from "react";

const requests = [];
const server = createServer(({ url }, response) => {
  requests.push(url);
  response.end(
    url.startsWith("/css2")
      ? "@font-face { font-family: 'Inter'; src: url(/inter.woff2); unicode-range: U+0-FF }"
      : url,
  );
});

await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));

const origin = `http://127.0.0.1:${server.address().port}`;

try {
  const fonts = await googleFonts({
    baseUrl: `${origin}/css2`,
    families: [{ name: "Inter", weight: [700, 400], style: ["italic", "normal"] }],
  });

  assert.equal(subsetFonts({ fonts, source: "a" }).length, 1);
  assert.match(decodeURIComponent(requests[0]), /ital,wght@0,400;0,700;1,400;1,700/);

  const images = await prepareImages({
    node: container({
      children: ["#a", "#b"].map((fragment) => image({ src: `${origin}/i.svg${fragment}` })),
    }),
    allowUrl: () => true,
    signal: new AbortController().signal,
  });

  assert.equal(images.length, 2);
  assert.deepEqual(requests.slice(1), ["/i.svg"]);
} finally {
  server.close();
  server.closeIdleConnections?.();
}

const cancelled = new AbortController();
const pending = prepareImages({
  node: image({ src: "https://example.com/a.png" }),
  signal: cancelled.signal,
  fetch: (_url, { signal }) =>
    new Promise((_resolve, reject) => {
      signal.addEventListener("abort", () => reject(signal.reason));
    }),
});

cancelled.abort(new Error("cancelled"));
await assert.rejects(pending, /cancelled/);

const emoji = extractEmojis(text("launch 🚀"), "twemoji");

assert.equal(emoji.type, "container");
assert.equal(
  (await prepareImages({ node: emoji, fetch: async () => new Response("svg") })).length,
  1,
);
assert.equal(fromHtml("<style>p { color: red }</style><p>Hello</p>").css.length, 1);
assert.ok((await fromJsx(createElement("p", { style: { color: "red" } }, "Hello"))).node);
