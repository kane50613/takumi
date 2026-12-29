// Writes the `LICENSE` npm packs with each package directory given, or with the current one: our
// own terms, then the notices of what the package has compiled or bundled in.
import { existsSync, globSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { basename, dirname, join } from "node:path";
import { $ } from "bun";

interface Crate {
  id: string;
  name: string;
  version: string;
  license: string | null;
  source: string | null;
  authors: string[];
  repository: string | null;
  manifest_path: string;
  targets: { kind: string[] }[];
}

interface Metadata {
  packages: Crate[];
  resolve: {
    nodes: { id: string; deps: { pkg: string; dep_kinds: { kind: string | null }[] }[] }[];
  };
}

const root = join(import.meta.dir, "..");
const compiledCrates: Record<string, string> = {
  "@takumi-rs/core": "takumi-napi",
  "@takumi-rs/wasm": "takumi-wasm",
  "takumi-pdf": "takumi-pdf-wasm",
  "takumi-paint": "takumi-paint-wasm",
  "@takumi-rs/cli": "takumi-cli",
};
const licenseFile = /^(licen[cs]e|copying|copyright|notice|unlicense)/i;

function read(...path: string[]): string {
  return readFileSync(join(root, ...path), "utf8").trim();
}

/** The text of a license file, whose attributions have to name files that exist. */
function attributions(file: string): string {
  const text = read(file);

  for (const [path] of text.matchAll(/\bsrc\/[\w/]+\.rs\b/g)) {
    if (!existsSync(join(root, dirname(file), path))) {
      throw new Error(`${file} names ${path}, which does not exist`);
    }
  }

  return text;
}

/** The sections of `THIRD-PARTY-NOTICES.md` that name `packageName`, with the files they link to. */
function notices(packageName: string): string[] {
  return read("THIRD-PARTY-NOTICES.md")
    .split(/^(?=## )/m)
    .slice(1)
    .filter((section) => section.includes(`\`${packageName}\``))
    .flatMap((section) => [
      section.trim(),
      ...[...section.matchAll(/\]\((takumi-[^)]+)\)/g)].map(([, file = ""]) => attributions(file)),
    ]);
}

/** The crates from a registry or git that end up in the binary of `crateName`. */
async function linkedCrates(crateName: string): Promise<Crate[]> {
  const platform = crateName.endsWith("-wasm")
    ? ["--filter-platform", "wasm32-unknown-unknown"]
    : [];
  const metadata: Metadata = await $`cargo metadata --format-version 1 --locked ${platform}`
    .cwd(root)
    .quiet()
    .json();
  const crates = new Map(metadata.packages.map((crate) => [crate.id, crate]));
  const nodes = new Map(metadata.resolve.nodes.map((node) => [node.id, node]));
  const start = metadata.packages.find(({ name, source }) => name === crateName && !source);

  if (!start) {
    throw new Error(`The workspace has no crate named ${crateName}`);
  }

  const linked = new Set<Crate>();
  const queue = [start.id];

  for (let id = queue.pop(); id !== undefined; id = queue.pop()) {
    const crate = crates.get(id);

    if (
      !crate ||
      linked.has(crate) ||
      crate.targets.some(({ kind }) => kind.includes("proc-macro"))
    ) {
      continue;
    }

    linked.add(crate);
    queue.push(
      ...(nodes.get(id)?.deps ?? [])
        .filter(({ dep_kinds }) => dep_kinds.some(({ kind }) => kind === null))
        .map(({ pkg }) => pkg),
    );
  }

  return [...linked]
    .filter(({ source }) => source)
    .sort((a, b) => a.name.localeCompare(b.name) || a.version.localeCompare(b.version));
}

function licenseFiles(directory: string): string[] {
  return readdirSync(directory, { withFileTypes: true })
    .filter((entry) => entry.isFile() && licenseFile.test(entry.name))
    .map(({ name }) => join(directory, name));
}

/** The license texts `crate` ships, only the MIT one when it leaves the choice. */
function shippedTexts({ license, manifest_path, source }: Crate): string[] {
  let directory = dirname(manifest_path);
  let files = licenseFiles(directory);

  // A workspace from git keeps them at its root, where cargo marks the checkout.
  while (
    files.length === 0 &&
    source?.startsWith("git+") &&
    !existsSync(join(directory, ".cargo-ok"))
  ) {
    directory = dirname(directory);
    files = licenseFiles(directory);
  }

  const mit = files.filter((file) => /mit/i.test(basename(file)));
  const chosen = mit.length > 0 && !license?.includes(" AND ") ? mit : files;

  return chosen.map((file) => readFileSync(file, "utf8").trim());
}

/** The texts for a crate that ships none: those of a crate from the same repository, else those of
 * its license. */
function borrowedTexts(crate: Crate, crates: Crate[]): string[] {
  const sameLicense = crates.filter(({ license }) => license === crate.license);
  const sibling = sameLicense.find(
    (other) => other.repository === crate.repository && shippedTexts(other).length > 0,
  );

  if (sibling) {
    return shippedTexts(sibling);
  }

  if (crate.license === "MIT" && crate.authors.length > 0) {
    const [, terms] = read("LICENSE-MIT").split(/^Copyright.*$/m);

    return [`MIT License\n\nCopyright (c) ${crate.authors.join(", ")}\n\n${terms?.trim()}`];
  }

  const mpl = sameLicense.find((other) => shippedTexts(other).length > 0);

  if (crate.license === "MPL-2.0" && mpl) {
    return shippedTexts(mpl);
  }

  throw new Error(`${crate.name} ${crate.version} (${crate.license}) ships no license text`);
}

async function crateNotices(crateName: string): Promise<string[]> {
  const crates = await linkedCrates(crateName);
  const cratesByText = new Map<string, string[]>();

  for (const crate of crates) {
    const shipped = shippedTexts(crate);
    const line =
      `- ${crate.name} ${crate.version} (${crate.license}) ${crate.repository ?? ""}`.trim();

    for (const text of shipped.length > 0 ? shipped : borrowedTexts(crate, crates)) {
      cratesByText.set(text, [...(cratesByText.get(text) ?? []), line]);
    }
  }

  return [
    "## Rust crates\n\nThe binary contains the crates below, each list above the license its crates carry.",
    ...[...cratesByText].map(([text, lines]) => `${lines.join("\n")}\n\n${text}`),
  ];
}

const own = [
  "Licensed under either of the MIT License or the Apache License, Version 2.0, at your option.",
  read("LICENSE-MIT"),
  read("LICENSE-APACHE"),
];

function write(directory: string, parts: string[]): void {
  const text = `${parts.join(`\n\n${"-".repeat(80)}\n\n`)}\n`;

  writeFileSync(join(directory, "LICENSE"), text);
  console.log(`${join(directory, "LICENSE")}: ${Math.ceil(text.length / 1000)} KB`);
}

for (const directory of process.argv.length > 2 ? process.argv.slice(2) : ["."]) {
  const { name }: { name: string } = JSON.parse(
    readFileSync(join(directory, "package.json"), "utf8"),
  );
  const product = name.startsWith("@takumi-rs/cli-") ? "@takumi-rs/cli" : name;
  const crate = compiledCrates[product];
  const full = [...own, ...notices(product), ...(crate ? await crateNotices(crate) : [])];

  // These two hold no binary: it is in the package of each platform, which napi creates in `npm`.
  if (name === "@takumi-rs/cli" || name === "@takumi-rs/core") {
    write(directory, own);
  } else {
    write(directory, full);
  }

  if (name === "@takumi-rs/core") {
    for (const manifest of globSync("npm/*/package.json", { cwd: directory })) {
      write(join(directory, dirname(manifest)), full);
    }
  }
}
