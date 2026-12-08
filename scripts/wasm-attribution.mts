import { appendFileSync, existsSync, mkdtempSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { basename, join } from "node:path";
import { $ } from "bun";

const [wasm, artifact, csvPath] = process.argv.slice(2);

if (!csvPath) {
  throw new Error("usage: bun scripts/wasm-attribution.mts <names wasm> <artifact> <csv path>");
}

const { BASE_REF, GITHUB_REPOSITORY, GITHUB_STEP_SUMMARY } = process.env;
const rustPath = /^[<&*[ ]*(?:dyn |mut |const )?([A-Za-z_]\w*)(?:\[[0-9a-f]+\])?::([A-Za-z_]\w*)?/;
const row = /^(?:"((?:[^"]|"")*)"|([^,]*)),(\d+),/;
const sizes = new Map<string, number>();

for (const line of (await $`twiggy top -n 100000000 -f csv ${wasm}`.text()).split("\n")) {
  const match = row.exec(line);
  const name = match?.[1]?.replaceAll('""', '"') ?? match?.[2];

  if (!match || !name || name.endsWith("subsection")) {
    continue;
  }

  const path = rustPath.exec(name);
  const key = path
    ? `${path[1]},${path[2] ?? ""}`
    : `${name.startsWith("data segment") ? "(data)" : "(other)"},`;

  sizes.set(key, (sizes.get(key) ?? 0) + Number(match[3]));
}

writeFileSync(
  csvPath,
  `crate,module,bytes\n${[...sizes]
    .sort(([a], [b]) => (a < b ? -1 : 1))
    .map(([key, bytes]) => `${key},${bytes}`)
    .join("\n")}\n`,
);

const byCrate = (entries: Iterable<[string, number]>) => {
  const crates = new Map<string, number>();

  for (const [key, bytes] of entries) {
    const crate = key.split(",")[0];
    crates.set(crate, (crates.get(crate) ?? 0) + bytes);
  }

  return crates;
};

const readBase = async () => {
  if (!BASE_REF) {
    return undefined;
  }

  const run = (
    await $`gh run list -R ${GITHUB_REPOSITORY} --workflow ci.yml --branch ${BASE_REF} --status success -L 1 --json databaseId -q ${".[0].databaseId"}`
      .nothrow()
      .text()
  ).trim();
  const directory = mkdtempSync(join(tmpdir(), "base-"));
  const download = run
    ? await $`gh run download ${run} -R ${GITHUB_REPOSITORY} -n ${artifact} -D ${directory}`
        .nothrow()
        .quiet()
    : undefined;
  const file = join(directory, basename(csvPath));

  if (download?.exitCode !== 0 || !existsSync(file)) {
    return undefined;
  }

  const lines = (await Bun.file(file).text()).trim().split("\n").slice(1);
  return byCrate(
    lines.map((line): [string, number] => {
      const [crate, module, bytes] = line.split(",");
      return [`${crate},${module}`, Number(bytes)];
    }),
  );
};

const crates = byCrate(sizes);
const base = await readBase();
const shown = new Set(
  [...crates]
    .sort(([, a], [, b]) => b - a)
    .slice(0, 12)
    .map(([crate]) => crate),
);

for (const crate of new Set([...crates.keys(), ...(base?.keys() ?? [])])) {
  if (Math.abs((crates.get(crate) ?? 0) - (base?.get(crate) ?? 0)) >= 1024 && base) {
    shown.add(crate);
  }
}

const lines = [
  `| crate | bytes | change from \`${BASE_REF || "base"}\` |`,
  "| --- | ---: | ---: |",
];

for (const crate of [...shown].sort((a, b) => (crates.get(b) ?? 0) - (crates.get(a) ?? 0))) {
  const bytes = crates.get(crate) ?? 0;
  const change = base
    ? `${bytes - (base.get(crate) ?? 0) >= 0 ? "+" : ""}${bytes - (base.get(crate) ?? 0)}`
    : "n/a";
  lines.push(`| ${crate} | ${bytes} | ${change} |`);
}

appendFileSync(GITHUB_STEP_SUMMARY ?? "/dev/stdout", `${lines.join("\n")}\n`);
