import assert from "node:assert/strict";
import { ImageResponse as CompatImageResponse } from "@takumi-rs/image-response";
import { createElement } from "react";
import { measure, render, renderSvg } from "takumi-js";
import "takumi-js/helpers";
import "takumi-js/helpers/emoji";
import "takumi-js/helpers/html";
import "takumi-js/helpers/jsx";
import "takumi-js/node";
import { ImageResponse } from "takumi-js/response";
import "takumi-js/wasm";
import "takumi-js/wasm/no-init";

const size = { width: 200, height: 100 };
const card = createElement("p", { tw: "text-red-500" }, "Hello");

assert.equal(Buffer.from(await render(card, size)).toString("latin1", 1, 4), "PNG");
assert.match(await renderSvg(card, size), /^<svg/);
assert.equal((await measure(card, size)).width, 200);

for (const Response of [ImageResponse, CompatImageResponse]) {
  const image = await new Response(card, size).arrayBuffer();

  assert.equal(Buffer.from(image).toString("latin1", 1, 4), "PNG");
}
