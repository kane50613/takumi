import { afterAll, describe, expect, test } from "bun:test";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";

// `takumi-js` picks its backend by export condition: native by default, and WebAssembly under
// `workerd` and `browser`, so the native `.node` binary never reaches a Worker or browser bundle.
// We bundle tiny consumers and assert which backend, and which output's code, got pulled in.
//
// Each case runs in its own `bun build` process, since in-process Bun.build reuses the running
// process's module resolution. Requires `bun run build` first. The fixture lives inside the repo so
// module resolution reaches the workspace.

const dir = mkdtempSync(join(import.meta.dir, "..", "node_modules", ".bundler-fixture-"));

/** A consumer of `names` from `takumi-js`, kept so tree-shaking can't drop them. */
function consumer(...names: string[]): string {
  const path = join(dir, `${names.join("-")}.ts`);

  writeFileSync(
    path,
    `import { ${names.join(", ")} } from "takumi-js";\nglobalThis.__keep = [${names.join(", ")}];\n`,
  );

  return path;
}

const images = consumer("render");

afterAll(() => rmSync(dir, { recursive: true, force: true }));

// Leave the backend packages as bare imports so we can assert on the specifier
// and skip the .wasm/.node loaders the host bundler would otherwise need.
const external = ["@takumi-rs/core", "@takumi-rs/wasm", "@takumi-rs/wasm/*"];

/** Bundles with only the native addon external, the way a real app builds. */
function bundleForReal(opts: { target: string }) {
  const outdir = mkdtempSync(join(import.meta.dir, "..", "node_modules", ".bundler-out-"));
  const result = Bun.spawnSync([
    "bun",
    "build",
    images,
    `--target=${opts.target}`,
    `--outdir=${outdir}`,
    "--external=@takumi-rs/core",
  ]);

  rmSync(outdir, { recursive: true, force: true });

  return result;
}

function bundle(entry: string, opts: { target?: string; conditions?: readonly string[] }): string {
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

/** Whether `code` imports `specifier`, statically or dynamically, where a bundler follows it. */
function imports(code: string, specifier: string): boolean {
  const quoted = JSON.stringify(specifier);

  return code.includes(`from ${quoted}`) || code.includes(`import(${quoted})`);
}

describe("takumi-js renders natively by default", () => {
  test.each(["bun", "node"])("%s → native core, never WASM", (target) => {
    const code = bundle(images, { target });

    expect(imports(code, "@takumi-rs/core")).toBe(true);
    expect(imports(code, "@takumi-rs/wasm")).toBe(false);
    expect(imports(code, "@takumi-rs/wasm/auto")).toBe(false);
  });

  test("Nitro's unwasm condition still renders natively", () => {
    const code = bundle(images, { target: "node", conditions: ["unwasm"] });

    expect(imports(code, "@takumi-rs/core")).toBe(true);
    expect(imports(code, "@takumi-rs/wasm/auto")).toBe(false);
  });

  // Only the native addon needs externalizing: its `.node` binary must resolve from node_modules.
  // Every other import takumi-js pulls in has to survive a real bundle, so a host never has to
  // externalize the package itself, nor install `@takumi-rs/wasm` to paint.
  test.each(["node", "bun"])("bundles for %s with only the native addon external", (target) => {
    const result = bundleForReal({ target });

    expect(result.stderr.toString()).toBe("");
    expect(result.exitCode).toBe(0);
  });
});

describe("takumi-js renders with WebAssembly under workerd and browser", () => {
  test.each([
    { target: "browser", conditions: [] },
    { target: "node", conditions: ["workerd"] },
    { target: "node", conditions: ["workerd", "unwasm"] },
    { target: "bun", conditions: ["browser"] },
  ])("$target $conditions → WASM auto, never native core", ({ target, conditions }) => {
    const code = bundle(images, { target, conditions });

    expect(imports(code, "@takumi-rs/wasm/auto")).toBe(true);
    expect(code).not.toContain("@takumi-rs/core");
  });
});

// A bundle loads an output's code only when it imports that output's function.
describe("takumi-js leaves out the outputs a bundle never imports", () => {
  test.each([
    { names: ["render"], pdf: false, paint: false },
    { names: ["ImageResponse"], pdf: false, paint: false },
    { names: ["render", "renderPdf"], pdf: true, paint: false },
    { names: ["paint"], pdf: false, paint: true },
    { names: ["Renderer"], pdf: true, paint: true },
  ])("$names", ({ names, pdf, paint }) => {
    const code = bundle(consumer(...names), { target: "browser" });

    expect(imports(code, "@takumi-rs/wasm/pdf")).toBe(pdf);
    expect(imports(code, "@takumi-rs/wasm/paint")).toBe(paint);
  });
});

// Wrangler loads a bare `.wasm` import as a `WebAssembly.Module`. A `?url` or
// `?module` suffix, or a `new URL` reference, would not load under workerd.
describe("takumi-js's ImageResponse under workerd", () => {
  test.each([[["workerd"]], [["workerd", "worker"]]])(
    "%p imports the bare WASM binary",
    (conditions) => {
      const built = Bun.spawnSync([
        "bun",
        "build",
        consumer("ImageResponse"),
        "--external=*.wasm",
        ...conditions.map((condition) => `--conditions=${condition}`),
      ]);
      const code = built.stdout.toString();

      expect(built.exitCode).toBe(0);
      expect(code).toMatch(/import \w+ from "[^"]*takumi_wasm_bg\.wasm"/);
      expect(code).not.toContain("takumi_wasm_bg.wasm?");
      expect(code).not.toContain('new URL("../pkg/takumi_wasm_bg.wasm"');
    },
    60_000,
  );
});
