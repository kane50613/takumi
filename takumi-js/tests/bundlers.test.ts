import { afterAll, describe, expect, test } from "bun:test";
import { mkdtempSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";

// The `#backend` import map must hand each bundler/runtime the right backend by
// condition alone: native napi on Node/Bun, WASM everywhere else, and the native
// `.node` binary must never reach a worker/edge bundle. We bundle a tiny consumer
// under each condition set and assert which backend got pulled in.
//
// Each case runs in its own `bun build` process. In-process Bun.build reuses the
// running process's module resolution, so once another test imports the package
// at runtime (resolving `#backend` to napi), Bun.build returns that cached backend
// regardless of `conditions`. A fresh process per case avoids that poisoning.
// Requires `bun run build` first — `#backend` resolves to ./dist/backend/*. The
// fixture lives inside the repo so module resolution reaches the workspace.

const dir = mkdtempSync(join(import.meta.dir, "..", "node_modules", ".bundler-fixture-"));
const entry = join(dir, "entry.ts");

// Reference `render` so tree-shaking (the package sets `sideEffects: false`)
// can't drop the backend import we're asserting on.
writeFileSync(entry, "import { render } from 'takumi-js';\nglobalThis.__keep = render;\n");

afterAll(() => rmSync(dir, { recursive: true, force: true }));

// Leave the backend packages as bare imports so we can assert on the specifier
// and skip the .wasm/.node loaders the host bundler would otherwise need.
const external = ["@takumi-rs/core", "@takumi-rs/wasm", "@takumi-rs/wasm/*"];

/** Bundles with only the native addon external, the way a real app builds. */
function bundleForReal(opts: { target: string; conditions?: string[] }) {
  const outdir = mkdtempSync(join(import.meta.dir, "..", "node_modules", ".bundler-out-"));
  const args = [
    "build",
    entry,
    `--target=${opts.target}`,
    `--outdir=${outdir}`,
    "--external=@takumi-rs/core",
  ];

  for (const condition of opts.conditions ?? []) {
    args.push(`--conditions=${condition}`);
  }

  const result = Bun.spawnSync(["bun", ...args]);
  const files = readdirSync(outdir);

  rmSync(outdir, { recursive: true, force: true });

  return { result, files };
}

function bundle(opts: { target?: string; conditions?: string[] }): string {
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

describe("#backend resolution by import condition", () => {
  // node/bun select napi as the primary backend. The WASM backend is still
  // reachable as the `module` escape hatch, so it may appear too.
  test("bun → native core", () => {
    const code = bundle({ target: "bun" });

    expect(code).toContain("@takumi-rs/core");
  });

  test("node wins over unwasm → native core (WebContainer falls back at runtime)", () => {
    // Nitro sets both `unwasm` and `node` on its Node/Bun presets. Selecting the
    // native backend avoids inlining a >3MB base64 WASM blob into server chunks,
    // while `backend/node.ts` still falls back to WASM under WebContainer.
    const code = bundle({ target: "node", conditions: ["unwasm"] });

    expect(code).toContain("@takumi-rs/core");
    expect(code).not.toContain("@takumi-rs/wasm/auto");
  });

  test("edge-light + unwasm → WASM, never native core", () => {
    const code = bundle({ target: "node", conditions: ["edge-light", "unwasm"] });

    expect(code).toContain("@takumi-rs/wasm/auto");
    expect(code).not.toContain("@takumi-rs/core");
  });

  // workerd, worker, deno, and edge-light all resolve to this same backend.
  test("browser → WASM auto, never native core", () => {
    const code = bundle({ target: "browser" });

    expect(code).toContain("@takumi-rs/wasm/auto");
    expect(code).not.toContain("@takumi-rs/core");
  });

  // Only the native addon needs externalizing: its `.node` binary must resolve
  // from node_modules. Every other import takumi-js pulls in — including the
  // WebContainer fallback's WASM loader — has to survive a real bundle, so a
  // host never has to externalize the package itself. (The `unwasm`, `workerd`,
  // and `edge-light` loaders import the binary with their own bundler's syntax,
  // which only that bundler resolves, so they can't be asserted here.)
  test.each(["node", "bun"])("bundles for %s with only the native addon external", (target) => {
    const { result, files } = bundleForReal({ target });

    expect(result.stderr.toString()).toBe("");
    expect(result.exitCode).toBe(0);
    expect(files.filter((file) => file.endsWith(".wasm"))).toEqual([]);
  });

  // A bundler or file tracer that can follow a reference to the binary ships its
  // 4 MB beside the native addon.
  test("node holds no reference to the WASM binary", () => {
    const code = bundle({ target: "node" });

    expect(code).toContain("@takumi-rs/core");
    expect(code).not.toContain("@takumi-rs/wasm/wasm-url");
    expect(code).not.toContain("@takumi-rs/wasm/node");
  });

  test("importing render alone tree-shakes ImageResponse out", () => {
    const code = bundle({ target: "node" });

    expect(code).not.toContain("ImageResponse");
    expect(code).not.toContain("Failed to render image.");
  });
});

describe("takumi-js root ImageResponse bundling", () => {
  test.each([[["workerd"]], [["workerd", "worker"]]])(
    "%p imports the bare WASM binary",
    (conditions) => {
      const responseDir = mkdtempSync(join(import.meta.dir, "..", "node_modules", ".root-ir-"));
      const responseEntry = join(responseDir, "entry.mjs");

      writeFileSync(
        responseEntry,
        "import { ImageResponse } from 'takumi-js';\nglobalThis.__keep = ImageResponse;\n",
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

  test("node root ImageResponse loads native core without WASM", () => {
    const responseDir = mkdtempSync(join(import.meta.dir, "..", "node_modules", ".root-ir-node-"));
    const responseEntry = join(responseDir, "entry.mjs");

    writeFileSync(
      responseEntry,
      "import { ImageResponse } from 'takumi-js';\nglobalThis.__keep = ImageResponse;\n",
    );

    try {
      const built = Bun.spawnSync([
        "bun",
        "build",
        responseEntry,
        "--target=node",
        "--external=@takumi-rs/core",
        "--external=@takumi-rs/wasm",
        "--external=@takumi-rs/wasm/*",
      ]);
      const code = built.stdout.toString();

      expect(built.exitCode).toBe(0);
      expect(code).toContain("@takumi-rs/core");
      expect(code).not.toContain("@takumi-rs/wasm/wasm-url");
      expect(code).not.toContain("@takumi-rs/wasm/node");
    } finally {
      rmSync(responseDir, { recursive: true, force: true });
    }
  });
});

// Wrangler loads a bare `.wasm` import as a `WebAssembly.Module`. A `?url` or
// `?module` suffix, or a `new URL` reference, would not load under workerd.
describe("takumi-js/response under workerd", () => {
  test.each([[["workerd"]], [["workerd", "worker"]]])(
    "%p imports the bare WASM binary",
    (conditions) => {
      const responseDir = mkdtempSync(join(import.meta.dir, "..", "node_modules", ".workerd-"));
      const responseEntry = join(responseDir, "entry.mjs");

      writeFileSync(
        responseEntry,
        "import { ImageResponse } from 'takumi-js/response';\nglobalThis.__keep = ImageResponse;\n",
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
