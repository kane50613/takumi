import { expect, test } from "bun:test";
import { join } from "node:path";

// A runtime without the native addon, such as a WebContainer, renders with WebAssembly once Node.js
// runs with the `browser` export condition: `takumi-js` resolves to its WebAssembly build, and
// `@takumi-rs/wasm/auto` reads its binary from disk as it does on Node.js.
const loaders = [
  { format: "esm", load: 'const { render, renderPdf } = await import("takumi-js");' },
  { format: "cjs", load: 'const { render, renderPdf } = require("takumi-js");' },
];

// Prints the PNG and PDF signatures and whether the process loaded a native addon.
const renderSquare = `const dlopen = process.dlopen;
let native = false;
process.dlopen = (...args) => {
  native = true;
  return dlopen.apply(process, args);
};
const square = { tagName: "div", style: "width: 8px; height: 8px; background-color: red" };
Promise.all([render(square, { width: 8, height: 8 }), renderPdf(square)]).then(([png, pdf]) =>
  process.stdout.write(
    Buffer.from(png.subarray(1, 4)).toString() + " " + Buffer.from(pdf.subarray(1, 4)).toString() + " native=" + native,
  ),
);`;

// Runs under Node, after `bun run build`.
test.each(loaders)(
  "takumi-js renders with WebAssembly under the browser condition ($format)",
  ({ format, load }) => {
    const result = Bun.spawnSync(
      [
        "node",
        "--conditions=browser",
        `--input-type=${format === "esm" ? "module" : "commonjs"}`,
        "-e",
        `${load}\n${renderSquare}`,
      ],
      { cwd: join(import.meta.dir, "..") },
    );

    expect(result.stderr.toString()).toBe("");
    expect(result.stdout.toString()).toBe("PNG PDF native=false");
  },
  60_000,
);
