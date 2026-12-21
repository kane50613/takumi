import { appendFileSync, existsSync, readdirSync, statSync } from "node:fs";
import { basename, join } from "node:path";
import { $ } from "bun";
import { files } from "../takumi-wasm/package.json";
import { downloadBase } from "./wasm-artifact";

const { BASE_REF, GITHUB_REPOSITORY, GITHUB_STEP_SUMMARY, MAX_DELTA_BYTES, PR_NUMBER } =
  process.env;
const modules = files.filter((file) => file.endsWith(".wasm"));
const base = await downloadBase("wasm-package");
const limit = MAX_DELTA_BYTES ? Number(MAX_DELTA_BYTES) : Infinity;

if (MAX_DELTA_BYTES && (!Number.isSafeInteger(limit) || limit < 0)) {
  throw new Error("MAX_DELTA_BYTES must be a nonnegative integer.");
}

if (BASE_REF && !base) {
  console.warn(`::warning::No successful CI run on ${BASE_REF}. Skipping the size comparison.`);
}

type Size = { raw: number; gzip: number; brotli: number };

async function measure(path: string): Promise<Size> {
  return {
    raw: statSync(path).size,
    gzip: (await $`gzip -9 -c ${path}`.arrayBuffer()).byteLength,
    brotli: (await $`brotli -q 11 -c ${path}`.arrayBuffer()).byteLength,
  };
}

function total(sizes: Size[]): Size {
  return sizes.reduce((sum, size) => ({
    raw: sum.raw + size.raw,
    gzip: sum.gzip + size.gzip,
    brotli: sum.brotli + size.brotli,
  }));
}

function cell(bytes: number, before?: number): string {
  if (!before) {
    return String(bytes);
  }

  const delta = bytes - before;
  const sign = delta >= 0 ? "+" : "";

  return `${bytes} (${sign}${delta}, ${sign}${((100 * delta) / before).toFixed(2)}%)`;
}

function row(name: string, size: Size, before?: Size): string {
  return `| ${name} | ${cell(size.raw, before?.raw)} | ${cell(size.gzip, before?.gzip)} | ${cell(size.brotli, before?.brotli)} |`;
}

const lines = [
  `| Module in bytes${base ? ` (change from \`${BASE_REF}\`)` : ""} | Raw | gzip | Brotli |`,
  "| --- | ---: | ---: | ---: |",
];
const current: Size[] = [];
const previous: Size[] = [];
const overLimit: string[] = [];

for (const path of modules) {
  const name = basename(path);
  const size = await measure(path);
  const file = base && join(base, path);
  const before = file && existsSync(file) ? await measure(file) : undefined;

  lines.push(row(name, size, before));
  current.push(size);

  if (before) {
    previous.push(before);

    const delta = size.raw - before.raw;

    if (delta > limit) {
      overLimit.push(`${name} grew by ${delta} bytes`);
    }
  } else if (base) {
    console.log(`::notice::${name} is new in this PR.`);
  }
}

const sameModules =
  base &&
  previous.length === current.length &&
  readdirSync(join(base, "pkg")).filter((name) => name.endsWith(".wasm")).length === modules.length;

lines.push(row("Total", total(current), sameModules ? total(previous) : undefined));

const report = `${lines.join("\n")}\n`;

if (GITHUB_STEP_SUMMARY) {
  appendFileSync(GITHUB_STEP_SUMMARY, report);
} else {
  process.stdout.write(report);
}

if (overLimit.length) {
  // Re-running the job after adding the label must pick it up.
  const labels =
    await $`gh pr view ${PR_NUMBER} -R ${GITHUB_REPOSITORY} --json labels -q ${".labels[].name"}`.text();
  const allowed = labels.split("\n").includes("size-justified");

  for (const change of overLimit) {
    if (allowed) {
      console.log(`::notice::${change}. The size-justified label allows this increase.`);
    } else {
      console.error(
        `::error::${change}. This exceeds the ${limit} byte limit. Shrink the module or add the size-justified label.`,
      );
      process.exitCode = 1;
    }
  }
}
