import { appendFileSync, existsSync, writeFileSync } from "node:fs";
import { basename, join } from "node:path";
import { $ } from "bun";
import { downloadBase } from "./wasm-artifact";

const [wasm, artifact, csvPath] = process.argv.slice(2);

if (!wasm || !artifact || !csvPath) {
  throw new Error("usage: bun scripts/wasm-attribution.mts <names wasm> <artifact> <csv path>");
}

const { BASE_REF, GITHUB_STEP_SUMMARY } = process.env;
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
    const crate = key.slice(0, key.indexOf(","));

    crates.set(crate, (crates.get(crate) ?? 0) + bytes);
  }

  return crates;
};

const readBase = async () => {
  const directory = await downloadBase(artifact).catch(() => undefined);

  if (!directory) {
    return undefined;
  }

  const file = join(directory, basename(csvPath));

  if (!existsSync(file)) {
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
  if (base && Math.abs((crates.get(crate) ?? 0) - (base.get(crate) ?? 0)) >= 1024) {
    shown.add(crate);
  }
}

const lines = [
  `| crate | bytes | change from \`${BASE_REF || "base"}\` |`,
  "| --- | ---: | ---: |",
];

for (const crate of [...shown].sort((a, b) => (crates.get(b) ?? 0) - (crates.get(a) ?? 0))) {
  const bytes = crates.get(crate) ?? 0;
  const delta = bytes - (base?.get(crate) ?? 0);
  const change = base ? `${delta >= 0 ? "+" : ""}${delta}` : "n/a";
  lines.push(`| ${crate} | ${bytes} | ${change} |`);
}

appendFileSync(GITHUB_STEP_SUMMARY ?? "/dev/stdout", `${lines.join("\n")}\n`);
