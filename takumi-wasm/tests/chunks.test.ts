import { expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import { readChunksWith, Renderer } from "../bundlers/node";
import { renderPdf } from "@takumi-rs/wasm/pdf";

const document = {
  tagName: "div",
  style: "display: flex; width: 100%; height: 100%; background: linear-gradient(red, blue)",
  children: [
    { tagName: "p", style: "font-size: 24px; color: white", children: "Hello" },
    {
      tagName: "img",
      attributes: {
        src: "data:image/svg+xml,<svg xmlns='http://www.w3.org/2000/svg' width='8' height='8'/>",
      },
    },
  ],
};
const read = (chunk: string) =>
  readFileSync(new URL(`../pkg/takumi_wasm_${chunk}.wasm`, import.meta.url));

// Only a split build has chunks; `build:debug` leaves the module whole.
const split = await Bun.file(new URL("../pkg/takumi_wasm_pdf.wasm", import.meta.url)).exists();

test.if(split)(
  "renders images without loading a chunk, then loads one before its output",
  async () => {
    const loaded: string[] = [];

    readChunksWith((chunk) => {
      loaded.push(chunk);

      throw new Error(`a render loaded the ${chunk} chunk`);
    });

    using renderer = new Renderer();

    for (const format of ["png", "webp", "jpeg"] as const) {
      expect(
        (await renderer.render(document, { width: 64, height: 64, format })).length,
      ).toBeGreaterThan(0);
    }

    await renderer.measure(document, { width: 64, height: 64 });
    expect(loaded).toEqual([]);

    // `renderSvg` loads its chunk before the job, so the placeholders never run.
    expect(await renderer.renderSvg(document, { width: 64, height: 64 })).toStartWith("<svg");
    expect(await renderPdf(renderer, document)).toBeInstanceOf(Uint8Array);
    expect(loaded).toEqual([]);

    readChunksWith(read);
  },
);

// A browser has no way to read a chunk synchronously, so a call that reaches one before it loaded
// throws instead. A process of its own, since this one already registered a reader.
test.if(split)("a call into a chunk before it loads throws an error naming the chunk", () => {
  const script = `
    import { readFileSync } from "node:fs";
    import { initSync, Renderer } from "./pkg/takumi_wasm.js";

    initSync({ module: readFileSync("./pkg/takumi_wasm_bg.wasm") });

    try {
      new Renderer().beginPdf("<p>a</p>", undefined, {}, "pdf");
      console.log("no error");
    } catch (error) {
      console.log(error.message);
    }
  `;
  const run = Bun.spawnSync(["bun", "-e", script], {
    cwd: new URL("..", import.meta.url).pathname,
  });

  expect(run.stdout.toString()).toContain("takumi's pdf code has not loaded");
});
