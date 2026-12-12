import { afterAll, describe, expect, test } from "bun:test";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";

// The entry point picks the backend: `takumi-js` is native, and `takumi-js/wasm` is WASM under every
// target, so the native `.node` binary never reaches a worker or browser bundle. We bundle a tiny
// consumer of each entry and assert which backend got pulled in.
//
// Each case runs in its own `bun build` process, since in-process Bun.build reuses the running
// process's module resolution. Requires `bun run build` first. The fixture lives inside the repo so
// module resolution reaches the workspace.

const dir = mkdtempSync(join(import.meta.dir, "..", "node_modules", ".bundler-fixture-"));

/** A consumer of `specifier`'s `render`, kept so tree-shaking can't drop the backend import. */
function consumer(specifier: string): string {
  const path = join(dir, `${specifier.replaceAll("/", "-")}.ts`);

  writeFileSync(path, `import { render } from '${specifier}';\nglobalThis.__keep = render;\n`);

  return path;
}

const native = consumer("takumi-js");
const portable = consumer("takumi-js/wasm");

afterAll(() => rmSync(dir, { recursive: true, force: true }));

// Leave the backend packages as bare imports so we can assert on the specifier
// and skip the .wasm/.node loaders the host bundler would otherwise need.
const external = ["@takumi-rs/core", "@takumi-rs/wasm", "@takumi-rs/wasm/*"];

/** Bundles with only the native addon external, the way a real app builds. */
function bundleForReal(opts: { target: string; conditions?: string[] }) {
  const outdir = mkdtempSync(join(import.meta.dir, "..", "node_modules", ".bundler-out-"));
  const args = [
    "build",
    native,
    `--target=${opts.target}`,
    `--outdir=${outdir}`,
    "--external=@takumi-rs/core",
  ];

  for (const condition of opts.conditions ?? []) {
    args.push(`--conditions=${condition}`);
  }

  const result = Bun.spawnSync(["bun", ...args]);

  rmSync(outdir, { recursive: true, force: true });

  return result;
}

function bundle(entry: string, opts: { target?: string; conditions?: string[] }): string {
  const args = ["build", entry];

  if (opts.target) {
    args.push(`--target=${opts.target}`);
  }

  for (const condition of opts.conditions ?? []) {
    args.push(`--conditions=${condition}`);
  }

  for (const pkg of external) {
    args.push(`--external=${pkg}`);
  }

  const result = Bun.spawnSync(["bun", ...args]);

  expect(result.exitCode).toBe(0);

  return result.stdout.toString();
}

describe("takumi-js renders natively", () => {
  test.each(["bun", "node"])("%s → native core, never WASM auto", (target) => {
    const code = bundle(native, { target });

    expect(code).toContain("@takumi-rs/core");
    expect(code).not.toContain("@takumi-rs/wasm/auto");
  });

  test("Nitro's unwasm condition still renders natively", () => {
    const code = bundle(native, { target: "node", conditions: ["unwasm"] });

    expect(code).toContain("@takumi-rs/core");
    expect(code).not.toContain("@takumi-rs/wasm/auto");
  });

  // Only the native addon needs externalizing: its `.node` binary must resolve
  // from node_modules. Every other import takumi-js pulls in — including the
  // WebContainer fallback's WASM loader — has to survive a real bundle, so a
  // host never has to externalize the package itself.
  test.each(["node", "bun"])("bundles for %s with only the native addon external", (target) => {
    const result = bundleForReal({ target });

    expect(result.stderr.toString()).toBe("");
    expect(result.exitCode).toBe(0);
  });

  // `@takumi-rs/wasm/node` reads and instantiates the binary when evaluated, and
  // a bundler that inlines lazy chunks would evaluate it in every Node bundle.
  test("reaches the WASM binary only through its URL", () => {
    const code = bundle(native, { target: "node" });

    expect(code).toContain("@takumi-rs/core");
    expect(code).toContain("@takumi-rs/wasm/wasm-url");
    expect(code).not.toContain("@takumi-rs/wasm/node");
  });
});

describe("takumi-js/wasm renders through WASM", () => {
  test.each(["browser", "node", "bun"])("%s → WASM auto, never native core", (target) => {
    const code = bundle(portable, { target });

    expect(code).toContain("@takumi-rs/wasm/auto");
    expect(code).not.toContain("@takumi-rs/core");
  });
});

// Wrangler loads a bare `.wasm` import as a `WebAssembly.Module`. A `?url` or
// `?module` suffix, or a `new URL` reference, would not load under workerd.
describe("takumi-js/wasm/response under workerd", () => {
  test.each([[["workerd"]], [["workerd", "worker"]]])(
    "%p imports the bare WASM binary",
    (conditions) => {
      const responseDir = mkdtempSync(join(import.meta.dir, "..", "node_modules", ".workerd-"));
      const responseEntry = join(responseDir, "entry.mjs");

      writeFileSync(
        responseEntry,
        "import { ImageResponse } from 'takumi-js/wasm/response';\nglobalThis.__keep = ImageResponse;\n",
      );

      try {
        const built = Bun.spawnSync([
          "bun",
          "build",
          responseEntry,
          "--external=*.wasm",
          ...conditions.map((condition) => `--conditions=${condition}`),
        ]);
        const code = built.stdout.toString();

        expect(built.exitCode).toBe(0);
        expect(code).toMatch(/import \w+ from "[^"]*takumi_wasm_bg\.wasm"/);
        expect(code).not.toContain("takumi_wasm_bg.wasm?");
        expect(code).not.toContain('new URL("../pkg/takumi_wasm_bg.wasm"');
      } finally {
        rmSync(responseDir, { recursive: true, force: true });
      }
    },
    60_000,
  );
});
