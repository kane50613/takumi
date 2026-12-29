import { mock } from "bun:test";
import * as helpers from "@takumi-rs/helpers";
import type { FontDetails } from "../../src";
import * as pdf from "../../../takumi-pdf-js/src/primitives";
import { asset, font } from "./assets";
import { markup } from "./markup";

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
type Band = { header?: unknown; footer?: unknown };
type Options = Band & {
  fonts?: Face[];
  renderer?: Renderer;
  images?: { src: string }[] | { sources?: { src: string }[] };
  signal?: AbortSignal;
  pages?: Record<string, Band>;
};
async function bands<T extends Band>(page: T): Promise<T> {
  return { ...page, header: await markup(page.header), footer: await markup(page.footer) };
}
async function capture(input: unknown, opts: Options = {}, pdf = false) {
  const { renderer, fonts, images, signal: _, pages, ...rest } = opts;
  const rules = Object.entries(pages ?? {}).map(async ([rule, page]) => [rule, await bands(page)]);
  const sources = Array.isArray(images) ? images : images?.sources;
  return {
    pdf,
    node: await markup(input),
    options: {
      ...(await bands(rest)),
      pages: pages && Object.fromEntries(await Promise.all(rules)),
    },
    fonts: (fonts ?? renderer?.fonts)?.map(({ name, weight, style }) => ({ name, weight, style })),
    images: sources?.map((i) => i.src),
  };
}
function render(input: unknown, opts?: Options, pdf = false) {
  calls.push(capture(input, opts, pdf));
  return new Uint8Array();
}
class ImageResponse extends Response {
  constructor(input: unknown, opts?: Options) {
    super(render(input, opts));
  }
}
for (const name of ["takumi-js/response", "@takumi-rs/image-response"]) {
  mock.module(name, () => ({ ImageResponse, default: ImageResponse }));
}
// Each version draws its own page counters, so only their names are recorded.
const primitives = Object.fromEntries(
  Object.keys(pdf).map((type) => [type, (props = {}) => ({ type, props })]),
);
mock.module("takumi-pdf/primitives", () => primitives);
mock.module("takumi-js", () => ({ render }));
mock.module("takumi-pdf", () => ({
  ...primitives,
  PdfRenderer: Renderer,
  render: (input: unknown, opts: Options) => render(input, opts, true),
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
