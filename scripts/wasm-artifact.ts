import { mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { $ } from "bun";

/** Downloads one artifact from the latest successful CI run on the base branch. */
export async function downloadBase(artifact: string): Promise<string | undefined> {
  const { BASE_REF, GITHUB_REPOSITORY } = process.env;

  if (!BASE_REF) {
    return undefined;
  }

  const run = (
    await $`gh run list -R ${GITHUB_REPOSITORY} --workflow ci.yml --branch ${BASE_REF} --status success -L 1 --json databaseId -q ${".[0].databaseId"}`.text()
  ).trim();

  if (!run) {
    return undefined;
  }

  const directory = mkdtempSync(join(tmpdir(), "wasm-base-"));

  await $`gh run download ${run} -R ${GITHUB_REPOSITORY} -n ${artifact} -D ${directory}`.quiet();

  return directory;
}
