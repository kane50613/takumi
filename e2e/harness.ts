import { Glob } from "bun";
import { cpSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:net";
import { join } from "node:path";

const SERVER_TIMEOUT_MS = 60_000;

export interface Served {
  status: number;
  headers: Headers;
  body: Buffer;
}

export function run(command: string[], cwd: string): void {
  const { exitCode } = Bun.spawnSync(command, { cwd, stdout: "inherit", stderr: "inherit" });

  if (exitCode !== 0) {
    throw new Error(`${command.join(" ")} exited with ${exitCode}`);
  }
}

/**
 * Packs the built `packages`, each at its directory in the repository, into the fixture at `root` and
 * installs them there with its other dependencies.
 */
export function installPacked(root: string, packages: Record<string, string>): void {
  const repo = join(root, "..", "..");
  const packs = join(root, ".packs");

  rmSync(packs, { recursive: true, force: true });
  rmSync(join(root, "node_modules"), { recursive: true, force: true });
  rmSync(join(root, "bun.lock"), { force: true });
  mkdirSync(packs);

  for (const [name, directory] of Object.entries(packages)) {
    run(
      ["bun", "pm", "pack", "--quiet", "--filename", join(packs, `${name}.tgz`)],
      join(repo, directory),
    );
  }

  const platformPackage = packPlatformPackage(repo, packs);

  const config = join(repo, "bunfig.toml");
  run(["bun", "install", `--config=${config}`], root);
  run(["bun", "add", `--config=${config}`, "--no-save", platformPackage], root);
}

/** Packs the local `.node` of `takumi-napi` as the per-platform package the published `@takumi-rs/core` loads it from. */
function packPlatformPackage(repo: string, packs: string): string {
  const [binary] = [...new Glob("core.*.node").scanSync(join(repo, "takumi-napi"))];

  if (!binary) {
    throw new Error("takumi-napi has no built core.*.node binary");
  }

  const name = `@takumi-rs/core-${binary.slice("core.".length, -".node".length)}`;
  const directory = join(packs, "platform");
  const packed = join(packs, "platform.tgz");

  mkdirSync(directory, { recursive: true });
  cpSync(join(repo, "takumi-napi", binary), join(directory, binary));
  writeFileSync(
    join(directory, "package.json"),
    JSON.stringify({ name, version: "0.0.0", main: binary }),
  );
  run(["bun", "pm", "pack", "--quiet", "--filename", packed], directory);

  return packed;
}

export async function runLogged(
  command: string[],
  options: { cwd: string; env?: Record<string, string>; log: string },
) {
  const stream = Bun.file(options.log);
  const process = Bun.spawn(command, {
    cwd: options.cwd,
    env: { ...Bun.env, ...options.env },
    stdout: stream,
    stderr: stream,
  });

  return { exitCode: await process.exited, output: () => readFileSync(options.log, "utf8") };
}

export function tail(text: string): string {
  const lines = text.trim().split("\n");

  return (lines.find((line) => /\w+Error: /.test(line)) ?? lines.slice(-6).join(" | ")).slice(
    0,
    300,
  );
}

export async function freePort(): Promise<number> {
  const server = createServer();

  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));

  const address = server.address();

  await new Promise((resolve) => server.close(resolve));

  if (typeof address !== "object" || !address) {
    throw new Error("could not reserve a port");
  }

  return address.port;
}

/** Starts a server on `port` and fetches `path` once it answers. A dev server answers 503 while it builds, so that counts as not ready. */
export async function serve(
  command: string[],
  options: { cwd: string; port: number; path: string; log: string; env?: Record<string, string> },
): Promise<Served | undefined> {
  const stream = Bun.file(options.log);
  const server = Bun.spawn(command, {
    cwd: options.cwd,
    env: { ...Bun.env, PORT: String(options.port), HOSTNAME: "127.0.0.1", ...options.env },
    stdout: stream,
    stderr: stream,
  });
  const deadline = Date.now() + SERVER_TIMEOUT_MS;

  try {
    while (Date.now() < deadline && server.exitCode === null) {
      try {
        const response = await fetch(`http://127.0.0.1:${options.port}${options.path}`, {
          signal: AbortSignal.timeout(Math.max(deadline - Date.now(), 1)),
        });
        const body = Buffer.from(await response.arrayBuffer());

        if (response.status !== 503) {
          return { status: response.status, headers: response.headers, body };
        }
      } catch {
        // Not listening yet.
      }

      await Bun.sleep(500);
    }

    return undefined;
  } finally {
    server.kill();
    await server.exited;
  }
}
