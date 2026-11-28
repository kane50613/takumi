import { readdirSync } from "node:fs";
import { join, relative } from "node:path";
import { Miniflare } from "miniflare";

const [directory, entry] = process.argv.slice(2);

/** Every module under `directory`, entry first, as Wrangler uploads a Worker it does not bundle. */
function modules() {
  const found = readdirSync(directory, { recursive: true, encoding: "utf8" })
    .map((path) => relative(directory, join(directory, path)))
    .flatMap((path) => {
      if (/\.m?js$/.test(path)) {
        return [{ type: "ESModule" as const, path }];
      }

      return path.endsWith(".wasm") ? [{ type: "CompiledWasm" as const, path }] : [];
    });

  return [
    ...found.filter((module) => module.path === entry),
    ...found.filter((module) => module.path !== entry),
  ].map((module) => ({ ...module, path: join(directory, module.path) }));
}

const miniflare = new Miniflare({
  modules: modules(),
  modulesRoot: directory,
  compatibilityDate: "2025-10-30",
  compatibilityFlags: ["nodejs_compat"],
});

try {
  const response = await miniflare.dispatchFetch("http://e2e/");
  const body = Buffer.from(await response.arrayBuffer());

  console.log(`status ${response.status}`);
  console.log(`magic ${body.subarray(0, 4).toString("hex")}`);

  if (response.status !== 200) {
    console.log(body.toString().slice(0, 300));
  }
} finally {
  await miniflare.dispose();
}
