import { appendFileSync, cpSync, mkdirSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { freePort, runLogged, serve, tail } from "../harness";

interface Cell {
  name: string;
  /** Directory the commands run in, relative to this folder. */
  cwd: string;
  build?: string[];
  env?: Record<string, string>;
  /** Build output, relative to `cwd`. The server runs from a copy of it with no parent node_modules. */
  out?: string;
  /** Starts a server that serves the PDF at `path`. */
  serve: (port: number) => string[];
  /** The route the PDF is at, or by default `/`. */
  path?: string;
  backend: "native" | "wasm";
}

const PDF_MAGIC = "%PDF-";
const root = import.meta.dir;
const logs = join(root, ".logs");
const nitro = "../node_modules/.bin/nitro";
const nuxt = "../node_modules/.bin/nuxt";
const next = "../node_modules/.bin/next";

/** A server a bundler wrote to one file, which finds `@takumi-rs/core` in the node_modules above it. */
const bundle = (name: string, build: string[], command: string[]): Cell => ({
  name,
  cwd: ".",
  build,
  serve: () => command,
  backend: "native",
});

/** `external` lists `takumi-pdf` in `serverExternalPackages`, which copies the native binding into the output. */
const nextBuild = (bundler: string, external: boolean, backend: Cell["backend"]): Cell => ({
  name: `next ${bundler} standalone${external ? " external" : ""}`,
  cwd: "next",
  env: external ? { TAKUMI_PDF_EXTERNAL: "1" } : undefined,
  build: [next, "build", `--${bundler}`],
  out: ".next/standalone",
  serve: () => ["node", "next/server.js"],
  path: "/pdf",
  backend,
});

const cells: Cell[] = [
  { name: "node", cwd: ".", serve: () => ["node", "src/server.ts"], backend: "native" },
  { name: "bun", cwd: ".", serve: () => ["bun", "src/server.ts"], backend: "native" },
  bundle(
    "bun build",
    ["bun", "build", "src/server.ts", "--target=bun", "--outdir", "out/bun"],
    ["bun", "out/bun/server.js"],
  ),
  bundle(
    "bun build --target=node",
    ["bun", "build", "src/server.ts", "--target=node", "--outdir", "out/bun-node"],
    ["node", "out/bun-node/server.js"],
  ),
  bundle(
    "bun build --compile",
    ["bun", "build", "src/server.ts", "--compile", "--outfile", "out/compile/server"],
    ["out/compile/server"],
  ),
  {
    name: "bun build --compile without node_modules",
    cwd: ".",
    build: ["bun", "build", "src/server.ts", "--compile", "--outfile", "out/compile-alone/server"],
    out: "out/compile-alone",
    serve: () => ["./server"],
    backend: "native",
  },
  bundle(
    "esbuild platform=node",
    [
      "node_modules/.bin/esbuild",
      "src/server.ts",
      "--bundle",
      "--platform=node",
      "--format=esm",
      "--outfile=out/esbuild/server.js",
      "--log-level=warning",
    ],
    ["node", "out/esbuild/server.js"],
  ),
  bundle(
    "vite ssr noExternal",
    ["node_modules/.bin/vite", "build", "-c", "vite.config.ts"],
    ["node", "out/vite/server.js"],
  ),
  // Next.js bundles `takumi-pdf` here, and Turbopack does not trace the import it leaves alone.
  nextBuild("turbopack", false, "wasm"),
  nextBuild("turbopack", true, "native"),
  nextBuild("webpack", false, "native"),
  nextBuild("webpack", true, "native"),
  {
    name: "nitro dev",
    cwd: "nitro",
    serve: (port) => [nitro, "dev", "--port", String(port)],
    backend: "native",
  },
  {
    name: "nitro build",
    cwd: "nitro",
    build: [nitro, "build"],
    out: ".output",
    serve: () => ["node", "server/index.mjs"],
    backend: "native",
  },
  {
    name: "nuxt dev",
    cwd: "nuxt",
    serve: (port) => [nuxt, "dev", "--no-fork", "--host", "127.0.0.1", "--port", String(port)],
    backend: "native",
  },
  {
    name: "nuxt build",
    cwd: "nuxt",
    build: [nuxt, "build"],
    out: ".output",
    serve: () => ["node", "server/index.mjs"],
    backend: "native",
  },
];

async function check(cell: Cell): Promise<string | undefined> {
  const cwd = join(root, cell.cwd);
  const log = join(logs, cell.name.replaceAll(/[^\w]+/g, "-"));
  let directory = cwd;

  if (cell.build) {
    if (cell.out) {
      rmSync(join(cwd, cell.out), { recursive: true, force: true });
    }

    const build = await runLogged(cell.build, { cwd, env: cell.env, log: `${log}-build.log` });

    if (build.exitCode !== 0) {
      return `build exited ${build.exitCode}: ${tail(build.output())}`;
    }
  }

  if (cell.out) {
    directory = mkdtempSync(join(tmpdir(), "takumi-pdf-e2e-"));
    cpSync(join(cwd, cell.out), directory, { recursive: true });
  }

  try {
    const port = await freePort();
    const response = await serve(cell.serve(port), {
      cwd: directory,
      port,
      path: cell.path ?? "/",
      log: `${log}-run.log`,
    });

    if (!response) {
      return `no response: ${tail(readFileSync(`${log}-run.log`, "utf8"))}`;
    }

    const magic = response.body.subarray(0, PDF_MAGIC.length).toString("latin1");

    if (
      response.status !== 200 ||
      response.headers.get("content-type") !== "application/pdf" ||
      magic !== PDF_MAGIC
    ) {
      return `status ${response.status} ${response.headers.get("content-type")}: ${tail(readFileSync(`${log}-run.log`, "utf8"))}`;
    }

    const backend = response.headers.get("x-backend");

    return backend === cell.backend
      ? undefined
      : `expected ${cell.backend}, rendered on ${backend}`;
  } finally {
    if (cell.out) {
      rmSync(directory, { recursive: true, force: true });
    }
  }
}

const selected = process.argv.slice(2);
const chosen =
  selected.length > 0
    ? cells.filter((cell) => selected.some((name) => cell.name.includes(name)))
    : cells;
const lines: string[] = [];
let failed = 0;
const started = performance.now();

rmSync(logs, { recursive: true, force: true });
mkdirSync(logs);

for (const cell of chosen) {
  const begin = performance.now();
  const failure = await check(cell);
  const seconds = ((performance.now() - begin) / 1000).toFixed(1);
  const line = `${failure ? "✗" : "✓"} ${cell.name} (${cell.backend}) ${seconds}s`;
  const entry = failure ? `${line}\n    ${failure}` : line;

  if (failure) {
    failed += 1;
  }

  lines.push(entry);
  console.log(entry);
}

const summary = `${chosen.length} cells in ${((performance.now() - started) / 1000).toFixed(0)}s, ${failed} failed`;

console.log(`\n${summary}`);

if (Bun.env.GITHUB_STEP_SUMMARY) {
  appendFileSync(
    Bun.env.GITHUB_STEP_SUMMARY,
    `\`\`\`\n${lines.join("\n")}\n\n${summary}\n\`\`\`\n`,
  );
}

process.exit(failed > 0 ? 1 : 0);
