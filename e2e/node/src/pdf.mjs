import assert from "node:assert/strict";
import { createElement } from "react";
import { render } from "takumi-pdf";
import { PageNumber } from "takumi-pdf/primitives";
import "takumi-pdf/no-init";
import "takumi-pdf/wasm-url";

const pdf = await render(createElement("p", {}, "Page ", createElement(PageNumber)));

assert.equal(Buffer.from(pdf).toString("latin1", 0, 5), "%PDF-");
