export interface Cell {
  name: string;
  /** Directory the build runs in, relative to this folder. */
  cwd?: string;
  env?: Record<string, string>;
  build: string[];
  /** Build output, relative to `cwd`. Inspected for the backend and run from. */
  out: string;
  runtime: "node" | "bun" | "workerd" | "none";
  /** File inside `out` to run, relative to it. */
  entry?: string;
  /** `script` prints `magic <hex>`. `server` listens on `PORT` and serves a PNG at `path`. */
  mode?: "script" | "server";
  path?: string;
  /** Runs from a copy of `out` with no parent node_modules. Off for outputs that import their dependencies. */
  isolated: boolean;
  backend: "native" | "wasm";
  /** The WebAssembly chunks the output ships, such as `pdf`. The others must stay out. */
  chunks?: string[];
  /** Why the cell fails. A cell that passes while it has one fails the job. */
  expectedFailure?: string;
}

const nitro = (preset: string, rest: Partial<Cell>): Cell => ({
  name: `nitro ${preset}`,
  cwd: "nitro",
  env: { NITRO_PRESET: preset },
  build: ["../node_modules/.bin/nitro", "build"],
  out: ".output",
  mode: "server",
  isolated: true,
  runtime: "node",
  backend: "wasm",
  ...rest,
});

export const cells: Cell[] = [
  {
    name: "wrangler",
    cwd: "wrangler",
    build: ["../node_modules/.bin/wrangler", "deploy", "--dry-run", "--outdir", "out"],
    out: "out",
    runtime: "workerd",
    entry: "worker.js",
    isolated: false,
    backend: "wasm",
    // Each output's chunk loads through a dynamic import, which Wrangler bundles.
    chunks: ["raster", "svg"],
    expectedFailure:
      "`renderPdf` and `paint` share the `takumi-js` import with `render`, so their dynamic imports sit in every bundle's module graph. Wrangler's esbuild emits the PDF and paint chunks those imports reach even after tree-shaking drops the imports.",
  },
  {
    name: "wrangler with PDF and paint",
    cwd: "wrangler-documents",
    build: ["../node_modules/.bin/wrangler", "deploy", "--dry-run", "--outdir", "out"],
    out: "out",
    runtime: "workerd",
    entry: "worker-documents.js",
    isolated: false,
    backend: "wasm",
    chunks: ["raster", "svg", "pdf", "paint"],
  },
  {
    name: "@cloudflare/vite-plugin",
    cwd: "cloudflare-vite",
    build: ["../node_modules/.bin/vite", "build"],
    out: "out",
    runtime: "workerd",
    entry: "e2e/index.js",
    isolated: false,
    backend: "wasm",
    chunks: ["raster", "svg"],
  },
  {
    name: "sveltekit adapter-cloudflare",
    cwd: "sveltekit-cloudflare",
    build: ["../node_modules/.bin/vite", "build"],
    out: ".svelte-kit/cloudflare/worker",
    runtime: "workerd",
    entry: "index.js",
    isolated: false,
    backend: "wasm",
    chunks: ["raster", "svg"],
  },
  {
    name: "vite browser",
    env: { E2E_ENTRY: "browser" },
    build: ["node_modules/.bin/vite", "build", "-c", "vite.browser.config.ts"],
    out: "out/vite-browser-browser",
    runtime: "bun",
    entry: "index.js",
    isolated: true,
    backend: "wasm",
    // Emitted for each image output, and fetched only when one runs.
    chunks: ["raster", "svg"],
    expectedFailure:
      "`renderPdf` and `paint` share the `takumi-js` import with `render`, so their dynamic imports sit in every bundle's module graph. Vite's `new URL` asset handling emits the PDF and paint chunks those imports reach even after tree-shaking drops the imports. The browser never fetches them.",
  },
  {
    name: "vite browser with PDF and paint",
    env: { E2E_ENTRY: "browser-documents" },
    build: ["node_modules/.bin/vite", "build", "-c", "vite.browser.config.ts"],
    out: "out/vite-browser-browser-documents",
    runtime: "bun",
    entry: "index.js",
    isolated: true,
    backend: "wasm",
    chunks: ["raster", "svg", "pdf", "paint"],
  },
  {
    name: "vite ssr noExternal",
    build: ["node_modules/.bin/vite", "build", "-c", "vite.ssr.config.ts"],
    out: "out/vite-ssr",
    runtime: "node",
    entry: "node.js",
    isolated: false,
    backend: "native",
  },
  {
    name: "esbuild platform=node",
    build: [
      "node_modules/.bin/esbuild",
      "src/node.ts",
      "--bundle",
      "--platform=node",
      "--format=esm",
      "--outfile=out/esbuild/node.js",
      "--log-level=warning",
    ],
    out: "out/esbuild",
    runtime: "node",
    entry: "node.js",
    isolated: false,
    backend: "native",
  },
  {
    name: "bun build --target=node",
    build: ["bun", "build", "src/node.ts", "--target=node", "--outdir", "out/bun"],
    out: "out/bun",
    runtime: "node",
    entry: "node.js",
    isolated: false,
    backend: "native",
  },
  nitro("node-server", {
    entry: "server/index.mjs",
    backend: "native",
  }),
  nitro("node-server", {
    name: "nitro node-server !unwasm",
    env: { NITRO_PRESET: "node-server", NITRO_EXPORT_CONDITIONS: "!unwasm" },
    entry: "server/index.mjs",
    backend: "native",
  }),
  nitro("bun", {
    runtime: "bun",
    entry: "server/index.mjs",
    backend: "native",
  }),
  nitro("bun", {
    name: "nitro bun !unwasm",
    env: { NITRO_PRESET: "bun", NITRO_EXPORT_CONDITIONS: "!unwasm" },
    runtime: "bun",
    entry: "server/index.mjs",
    backend: "native",
  }),
  // Nitro's Cloudflare presets set the `workerd` and `unwasm` conditions.
  nitro("cloudflare-module", {
    runtime: "workerd",
    entry: "server/index.mjs",
    chunks: ["raster", "svg"],
    expectedFailure:
      "`renderPdf` and `paint` share the `takumi-js` import with `render`, so their dynamic imports sit in every bundle's module graph. Nitro's Rollup build emits the PDF and paint chunks those imports reach even after tree-shaking drops the imports.",
  }),
  nitro("cloudflare-pages", {
    out: "dist/_worker.js",
    runtime: "workerd",
    entry: "index.js",
    chunks: ["raster", "svg"],
    expectedFailure:
      "`renderPdf` and `paint` share the `takumi-js` import with `render`, so their dynamic imports sit in every bundle's module graph. Nitro's Rollup build emits the PDF and paint chunks those imports reach even after tree-shaking drops the imports.",
  }),
  {
    name: "next turbopack standalone",
    cwd: "next-node",
    build: ["../node_modules/.bin/next", "build", "--turbopack"],
    out: ".next/standalone",
    runtime: "node",
    entry: "next-node/server.js",
    mode: "server",
    path: "/og",
    isolated: true,
    backend: "native",
  },
  {
    name: "next webpack standalone",
    cwd: "next-node",
    build: ["../node_modules/.bin/next", "build", "--webpack"],
    out: ".next/standalone",
    runtime: "node",
    entry: "next-node/server.js",
    mode: "server",
    path: "/og",
    isolated: true,
    backend: "native",
  },
];
