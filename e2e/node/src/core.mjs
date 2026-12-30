import assert from "node:assert/strict";
import { Renderer } from "@takumi-rs/core";

const renderer = new Renderer();
const html = `<p style="color: red">Hello <img src="data:image/svg+xml,<svg xmlns='http://www.w3.org/2000/svg' width='9' height='9'/>"></p>`;
const png = await renderer.render(html, { width: 200, height: 100 });

assert.equal(Buffer.from(png).toString("latin1", 1, 4), "PNG");
assert.match(await renderer.renderSvg(html, { width: 200, height: 100 }), /^<svg/);
assert.equal((await renderer.measure(html, { width: 200, height: 100 })).width, 200);
