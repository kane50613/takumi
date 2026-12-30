import assert from "node:assert/strict";
import { paint } from "takumi-paint";
import "takumi-paint/no-init";
import "takumi-paint/wasm-url";

const tree = await paint("<p>Hello <b>there</b></p>", { width: 200 });

assert.ok(tree.nodes.some((node) => node.type === "text"));
assert.ok(JSON.stringify(tree).includes("there"));
tree.free();
