import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { Miniflare, type WorkerOptions } from "miniflare";

const [directory, entry] = process.argv.slice(2);
if (directory === undefined || entry === undefined) {
  throw new Error("Usage: node workerd.ts <bundle directory> <entry module>");
}

const modules: NonNullable<WorkerOptions["config"]["manifest"]>["modules"] = {};

for (const path of readdirSync(directory, { recursive: true, encoding: "utf8" })) {
  if (/\.m?js$/.test(path)) {
    modules[path] = { type: "esm", contents: readFileSync(join(directory, path), "utf8") };
  } else if (path.endsWith(".wasm")) {
    modules[path] = { type: "wasm", contents: readFileSync(join(directory, path)) };
  }
}

const miniflare = new Miniflare({
  workers: [
    {
      config: {
        name: "e2e",
        compatibilityDate: "2025-10-30",
        compatibilityFlags: ["nodejs_compat"],
        manifest: { mainModule: entry, modulesRoot: directory, modules },
      },
    },
  ],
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
