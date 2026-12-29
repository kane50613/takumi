import { dirname } from "node:path";
import { font, image } from "./assets";
import type { FontDetails, RenderInput, RenderOptions, render } from "../../src";

export type Recording = {
  pdf: boolean;
  node: RenderInput;
  options: RenderOptions;
  fonts?: Omit<FontDetails, "data">[];
  images?: string[];
};

function entryOf(pkg: string, master: string): string {
  const root = process.env.RELEASE;
  return root ? Bun.resolveSync(pkg, root + "/") : Bun.resolveSync(master, import.meta.dir);
}

function drawerOf(pdf: boolean): string {
  return pdf
    ? entryOf("takumi-pdf", "../../../takumi-pdf-js/bundlers/bun.mjs")
    : entryOf("takumi-js", "../../dist/index.mjs");
}

/** The input `markup` recorded, with the components of the version that draws it. */
async function revive<T>(input: T): Promise<T> {
  const components = new Map<unknown, unknown>(
    Object.entries(
      await import(entryOf("takumi-pdf/primitives", "../../../takumi-pdf-js/dist/primitives.mjs")),
    ),
  );
  components.set("Component", ({ children }: { children: unknown }) => children);
  return JSON.parse(JSON.stringify(input), (_, value) => {
    if (value?.isEscaped === true) {
      return { ...value, toString: () => value.html };
    }
    return value?.props && components.has(value.type)
      ? { ...value, type: components.get(value.type) }
      : value;
  });
}

/** What the last drawing process loaded. */
export type Loaded = { name: string; version: string; files: string[] };
export const loadedFile: string = (process.env.TMPDIR ?? "/tmp") + "/loaded.json";

export async function replay(call: Recording, extra?: RenderOptions): Promise<Uint8Array> {
  const { pdf, node, options, fonts, images } = call;
  const draw: typeof render = (await import(drawerOf(pdf))).render;
  return draw(await revive(node), {
    ...(await revive(options)),
    ...(extra && "renderer" in extra ? { renderer: extra.renderer, signal: extra.signal } : {}),
    fonts: fonts?.map((face) => ({ ...face, data: font })),
    images: { sources: images?.map((src) => ({ src, data: image })), fetch: (url) => fetch(url) },
  });
}

if (import.meta.main) {
  const call: Recording = await Bun.stdin.json();
  await Bun.write(Bun.stdout, await replay(call));
  const entry = drawerOf(call.pdf);
  const { name, version } = await Bun.file(dirname(entry) + "/../package.json").json();
  const addons = Object.keys(require.cache).filter((path) => path.endsWith(".node"));
  await Bun.write(loadedFile, JSON.stringify({ name, version, files: [entry, ...addons] }));
}
