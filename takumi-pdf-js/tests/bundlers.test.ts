import { expect, test } from "bun:test";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";

// Nitro's `bun` preset sets both `bun` and `unwasm`. Under unwasm a `.wasm` import is a
// `WebAssembly.Module`, which the bun entry would mistake for a file path.
const cases = [
  {
    name: "bun with unwasm",
    conditions: ["bun", "unwasm"],
    loader: "?module",
    other: "readFile(",
  },
  { name: "bun alone", conditions: ["bun"], loader: "readFile(", other: "?module" },
];

test.each(cases)(
  "$name picks the matching loader",
  ({ conditions, loader, other }) => {
    const dir = mkdtempSync(join(import.meta.dir, "..", "node_modules", ".conditions-"));
    const entry = join(dir, "entry.mjs");

    writeFileSync(entry, `import { default as wasm } from "takumi-pdf";\n\nconsole.log(wasm);\n`);

    try {
      const built = Bun.spawnSync(
        [
          "bun",
          "build",
          entry,
          "--target=node",
          // The CI job that builds the wasm package has no build of it.
          "--external=@takumi-rs/core",
          "--external=*.wasm",
          "--external=*.wasm?module",
          ...conditions.map((condition) => `--conditions=${condition}`),
        ],
        {
          // Nitro builds with `production`. Bun's bundler takes that condition from NODE_ENV, which `bun test` sets to `test`.
          env: { ...Bun.env, NODE_ENV: "production" },
        },
      );

      expect(built.exitCode).toBe(0);
      expect(built.stdout.toString()).toContain(loader);
      expect(built.stdout.toString()).not.toContain(other);
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  },
  60_000,
);
