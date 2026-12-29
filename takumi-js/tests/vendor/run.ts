import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";

const dir = "takumi-js/tests/vendor";
const manifest: { repo?: string; commit?: string; file: string; local?: string[] }[] =
  await Bun.file(process.argv[2] ?? dir + "/manifest.json").json();
const inputs: unknown[][] = [];
for (const entry of manifest) {
  const { repo, commit, file, local = [] } = entry;
  const root = mkdtempSync(tmpdir() + "/vendor-");
  try {
    if (repo && (!/^[\w-]+\/[\w-][\w.-]*$/.test(repo) || !/^[a-f\d]{40}$/.test(commit ?? ""))) {
      throw new Error("Expected owner/repository and commit SHA");
    }
    for (const path of [file, ...local]) {
      if (path.split("/").some((part) => !part || part === ".." || part === ".")) {
        throw new Error("Invalid path");
      }
      const url = `https://raw.githubusercontent.com/${repo}/${commit}/${path.split("/").map(encodeURIComponent).join("/")}`;
      const source = repo
        ? await fetch(url, { redirect: "error" })
        : Bun.file("e2e/vendor/" + path);
      if (source instanceof Response && !source.ok) {
        throw new Error(`Download failed (${source.status})`);
      }
      await Bun.write(root + "/" + path, await source.bytes());
    }
    const result = Bun.spawnSync(["bash", dir + "/sandbox.sh", root], {
      stdin: Buffer.from(JSON.stringify(entry)),
      maxBuffer: 16 << 20,
      timeout: 30000,
    });
    if (!result.success) {
      // As JSON, since a line of the template's own could be a workflow command.
      const stderr = JSON.stringify(result.stderr.toString().slice(-4000));
      throw new Error(`Recording failed (${result.signalCode ?? result.exitCode}) ${stderr}`);
    }
    const calls: unknown = JSON.parse(result.stdout.toString());
    if (!Array.isArray(calls)) {
      throw new Error("No calls");
    }
    inputs.push(calls);
  } catch (error) {
    console.error(
      "Template",
      inputs.length + 1,
      error instanceof SyntaxError ? "Invalid recording" : error,
    );
    inputs.push([]);
  } finally {
    rmSync(root, { recursive: true });
  }
}
await Bun.write(Bun.stdout, JSON.stringify(inputs));
