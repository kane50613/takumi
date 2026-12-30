import { join } from "node:path";
import { run } from "../harness";

/** The script that uses each package as its users do, by the package's directory. */
const scripts = {
  "takumi-helpers": "src/helpers.mjs",
  "takumi-napi": "src/core.mjs",
  "takumi-js": "src/js.mjs",
  "takumi-image-response": "src/js.mjs",
  "takumi-wasm": "src/wasm.mjs",
  "takumi-pdf-js": "src/pdf.mjs",
  "takumi-paint": "src/paint.mjs",
  "takumi-cli/npm": "src/cli.mjs",
};

const root = import.meta.dir;
const byVersion = new Map<string, Set<string>>();

for (const [directory, script] of Object.entries(scripts)) {
  const manifest = await Bun.file(join(root, "..", "..", directory, "package.json")).json();
  const oldest = /^>=(\d+)(\.\d+)?(\.\d+)?$/.exec(manifest.engines.node);

  if (!oldest) {
    throw new Error(`${directory} promises Node ${manifest.engines.node}, not a lowest version`);
  }

  const version = [oldest[1], oldest[2] ?? ".0", oldest[3] ?? ".0"].join("");

  byVersion.set(version, (byVersion.get(version) ?? new Set()).add(script));
}

const node = (version: string) => `node-${version}`;

run(
  [
    "bun",
    "add",
    "--no-save",
    ...[...byVersion.keys()].map(
      (version) => `${node(version)}@npm:node-${process.platform}-${process.arch}@${version}`,
    ),
  ],
  root,
);

for (const [version, files] of byVersion) {
  for (const file of files) {
    console.log(`Node ${version}: ${file}`);
    run([join(root, "node_modules", node(version), "bin", "node"), file], root);
  }
}
