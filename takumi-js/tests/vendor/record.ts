import { mock } from "bun:test";
import { resolveDocument, sheetsOf, type DocumentInput } from "@takumi-rs/bindings-js";
import * as helpers from "@takumi-rs/helpers";
import type { FontDetails, RenderOptions } from "../../src";
import * as primitives from "../../../takumi-pdf-js/src/primitives";
import { asset, font } from "./assets";

const { file, call, args, request, options, cssExport } = await Bun.stdin.json();
console.log = console.error;
const readFileSync = (path: string | URL, encoding?: string) =>
  encoding
    ? '<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><circle cx="5" cy="5" r="4"/></svg>'
    : asset(String(path));
mock.module("node:fs", () => ({ readFileSync, mkdirSync() {}, writeFileSync() {} }));
mock.module("node:fs/promises", () => ({
  readFile: async (...args: Parameters<typeof readFileSync>) => readFileSync(...args),
  async writeFile() {},
}));
mock.module("takumi-js/helpers", () => ({
  ...helpers,
  googleFonts: async () => [{ name: "Geist", data: font }],
}));

const calls: Promise<unknown>[] = [];
type Face = Omit<FontDetails, "data">;
class Renderer {
  fonts: Face[] = [];
  registerFont(face: Face) {
    this.fonts.push(face);
  }
}
mock.module("takumi-js/node", () => ({ Renderer }));
type Options = Pick<RenderOptions, "css" | "jsx" | "stylesheets"> & {
  fonts?: Face[];
  renderer?: Renderer;
  images?: { src: string }[];
  header?: DocumentInput;
  footer?: DocumentInput;
  persistentImages?: { src: string }[];
};
async function capture(input: DocumentInput, opts: Options = {}, pdf = false) {
  const { jsx, renderer, fonts, images, persistentImages, css, stylesheets, ...rest } = opts;
  const doc = await resolveDocument(input, jsx);
  for (const band of ["header", "footer"] as const) {
    if (rest[band]) {
      const { node, css } = await resolveDocument(rest[band]);
      rest[band] = node;
      doc.css.push(...css);
    }
  }
  return {
    pdf,
    node: doc.node,
    options: { ...rest, css: sheetsOf(css ?? stylesheets, doc.css) },
    fonts: (fonts ?? renderer?.fonts)?.map(({ name, weight, style }) => ({ name, weight, style })),
    images: (images ?? persistentImages)?.map((i) => i.src),
  };
}
function render(input: DocumentInput, opts?: Options, pdf = false) {
  calls.push(capture(input, opts, pdf));
  return new Uint8Array();
}
class ImageResponse extends Response {
  constructor(input: DocumentInput, opts?: Options) {
    super(render(input, opts));
  }
}
for (const name of ["takumi-js/response", "@takumi-rs/image-response"]) {
  mock.module(name, () => ({ ImageResponse, default: ImageResponse }));
}
mock.module("takumi-pdf/primitives", () => primitives);
mock.module("takumi-js", () => ({ render }));
mock.module("takumi-pdf", () => ({
  PdfRenderer: Renderer,
  render: (input: DocumentInput, opts: Options) => render(input, opts, true),
}));

const mod = await import(`${import.meta.dir}/input/${file}`);
if (call) {
  const value = await mod[call](...(request ? [new Request(request)] : (args ?? [])));
  if (!calls.length) {
    const opts = options ?? mod.renderOptions ?? (await mod.getImageResponseOptions?.());
    render(value, cssExport ? { ...opts, css: mod[cssExport] } : opts);
  }
}
process.once("beforeExit", async () => {
  if (!calls.length) {
    throw new Error("No render call");
  }
  await Bun.write(Bun.stdout, JSON.stringify(await Promise.all(calls)));
});
