// Moves the code that only some outputs run out of a wasm-bindgen module into chunks loaded on
// first use, optimizes each module, and points the glue's imports at the chunks' placeholders.
// Splitting comes before wasm-opt, which would otherwise inline a chunk's entry into its caller.
// Usage: bun scripts/wasm-split.mts <pkg dir> <glue base name> <chunk rules> [wasm-opt flags...]
import { readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { $ } from "bun";
import { optimizeWasm } from "./binaryen";
import { Reader, renameImports, skipExpression, WasmModule } from "./wasm-module";
import { nameLinks } from "./wasm-order";

const [pkgDir, baseName, rulesFile, ...optFlags] = process.argv.slice(2);

if (!pkgDir || !baseName || !rulesFile) {
  throw new Error(
    "usage: bun scripts/wasm-split.mts <pkg dir> <glue base name> <chunk rules> [wasm-opt flags...]",
  );
}

// LLVM gives identical functions one body under one of their names, so a chunk's name could stand
// for code the core binary also runs, which would load the chunk on an unrelated render.
if (!process.env.RUSTFLAGS?.includes("-Zmerge-functions=disabled")) {
  throw new Error(
    "build the module with RUSTFLAGS including -Zmerge-functions=disabled to split it",
  );
}

/** What starts the name of each thing the primary module exports for the chunks. */
const LINK = "split.";
const primary = join(pkgDir, `${baseName}_bg.wasm`);
const glue = join(pkgDir, `${baseName}.js`);
/** The name fragments that identify a chunk's functions and the entries callers reach from outside. */
const rules = Object.entries<{ entries: string[]; functions: string[] }>(
  JSON.parse(readFileSync(rulesFile, "utf8")),
);
const chunks = rules.map(([chunk]) => chunk);
const [firstChunk] = chunks;
const chunkFile = (chunk: string) => join(pkgDir, `${baseName}_${chunk}.wasm`);

if (!firstChunk) {
  throw new Error(`${rulesFile} must name at least one chunk`);
}

/** Each function's name from the module's `name` section, by function index. */
function functionNames(bytes: Uint8Array): Map<number, string> {
  const names = new Map<number, string>();

  for (const [id, section] of new Reader(bytes).sections()) {
    if (id !== 0 || section.name() !== "name") {
      continue;
    }

    while (section.offset < section.bytes.length) {
      const subsection = section.byte();
      const end = section.u32() + section.offset;

      if (subsection === 1) {
        for (let count = section.u32(); count > 0; count--) {
          names.set(section.u32(), section.name());
        }
      }

      section.offset = end;
    }
  }

  return names;
}

/** The function in each slot the module's element segments fill, which code can reach through a table. */
function tableSlots(bytes: Uint8Array): number[] {
  const slots: number[] = [];
  const add = (index: number) => slots.push(index);

  for (const [id, section] of new Reader(bytes).sections()) {
    if (id !== 9) {
      continue;
    }

    for (let count = section.u32(); count > 0; count--) {
      const flags = section.u32();

      if (flags === 2 || flags === 6) {
        section.u32();
      }

      if (!(flags & 1)) {
        skipExpression(section);
      }

      if (flags & 3) {
        section.byte();
      }

      for (let elements = section.u32(); elements > 0; elements--) {
        if (flags & 4) {
          if (section.byte() === 0xd2) {
            add(section.u32());
          }

          skipExpression(section);
        } else {
          add(section.u32());
        }
      }
    }
  }

  return slots;
}

/**
 * The name the primary module exports the table a chunk's element segment fills, which holds the
 * placeholders until the chunk replaces them.
 */
function placeholderTable(bytes: Uint8Array): string {
  const tables: string[] = [];

  for (const [id, section] of new Reader(bytes).sections()) {
    if (id === 2) {
      for (let count = section.u32(); count > 0; count--) {
        section.name();

        const name = section.name();
        const kind = section.byte();

        if (kind === 1) {
          tables.push(name);
          section.byte();
        }

        // Every import's description, so the cursor reaches the next import.
        if (kind === 0) {
          section.u32();
        } else if (kind === 3) {
          section.byte();
          section.byte();
        } else {
          const flags = section.byte();

          section.u32();
          if (flags & 1) {
            section.u32();
          }
        }
      }
    }

    if (id === 9) {
      section.u32();

      const flags = section.u32();
      const table = tables[flags === 2 || flags === 6 ? section.u32() : 0];

      if (table) {
        return table;
      }
    }
  }

  throw new Error("no chunk fills a table the primary module exports");
}

/** The chunks whose rules match a function after stripping the crate hashes that change between builds. */
function named(name: string, kind: "functions" | "entries"): string[] {
  const path = name.replaceAll(/\[[0-9a-f]+\]/g, "");
  const matches: string[] = [];

  for (const [chunk, rule] of rules) {
    if (rule[kind].some((fragment) => path.includes(fragment))) {
      matches.push(chunk);
    }
  }

  return matches;
}

/** The calls between `file`'s functions, and the functions it exports and imports, by name. */
async function callGraph(file: string) {
  const callers = new Map<string, string[]>();
  const callees = new Map<string, string[]>();
  const exported = new Set<string>();
  const imported = new Set<string>();
  const graph = await $`wasm-opt ${file} --print-call-graph --quiet`.text();

  for (const line of graph.split("\n")) {
    const call = /^\s*"(.+)" -> "(.+)";/.exec(line);

    if (call?.[1] && call[2]) {
      callers.getOrInsertComputed(call[2], () => []).push(call[1]);
      callees.getOrInsertComputed(call[1], () => []).push(call[2]);
    } else if (line.includes('fillcolor="gray"')) {
      exported.add(/^\s*"(.+)" \[/.exec(line)?.[1] ?? "");
    } else if (line.includes('fillcolor="turquoise"')) {
      imported.add(/^\s*"(.+)" \[/.exec(line)?.[1] ?? "");
    }
  }

  return { callers, callees, exported, imported };
}

/** The name of the function in each table slot of `bytes`. */
function slotNames(bytes: Uint8Array): string[] {
  const names = functionNames(bytes);

  return tableSlots(bytes).map((index) => names.get(index) ?? "");
}

// Code built for the other return ABI either reaches a stub that traps, which `wasm-ld` names, or
// calls a function that returns a pair and reads it from memory nothing wrote.
const linked = readFileSync(primary);
const linkedNames = functionNames(linked);
const mismatched = [
  ...[...linkedNames.values()].filter((name) => name.startsWith("signature_mismatch:")),
  ...new WasmModule(linked).ignoringResults().map((index) => linkedNames.get(index) ?? `${index}`),
];

if (mismatched.length > 0) {
  throw new Error(`these functions disagree on the return ABI: ${mismatched.join(", ")}`);
}

// Rust builds a function per type it monomorphizes, so identical bodies repeat across the outputs.
// Binaryen keeps one of each, and a function that takes over another takes its callers and its
// table slots too. Callers stay in view of the rules below, but a slot is not: a function that
// took over the slot of one the rules give another home would load its chunk on whatever render
// calls through that slot, so it stays in the primary module.
const slotsBefore = slotNames(readFileSync(primary));
const callersBefore = (await callGraph(primary)).callers;

// The split strips names. Sorting here keeps the remaining instantiations of each generic
// close enough for Brotli to reuse their instruction sequences.
await $`wasm-opt ${primary} -g --duplicate-function-elimination --reorder-functions-by-name -o ${primary}`;

const input = readFileSync(primary);
const names = functionNames(input);
const { callers, callees, exported, imported } = await callGraph(primary);
const slotsAfter = slotNames(input);

if (slotsAfter.length !== slotsBefore.length) {
  throw new Error("duplicate function elimination changed the table's slots");
}

const home = (name: string) => named(name, "functions").join();
const pinned = new Set(
  slotsAfter.filter((name, slot) => home(name) !== home(slotsBefore[slot] ?? "")),
);

// An entry runs once its chunk loads, so one that took over a function the core binary calls would
// load the chunk on renders that never asked for it.
for (const name of names.values()) {
  if (named(name, "entries").length === 0) {
    continue;
  }

  const known = new Set(callersBefore.get(name));
  const taken = (callers.get(name) ?? []).filter((caller) => !known.has(caller));

  if (taken.length > 0) {
    throw new Error(`the entry ${name} took over a function ${taken.join(", ")} call`);
  }
}

// The rules name the candidates. One stays in the primary module when code outside its chunk can
// call it, through an export or directly, unless the rules name it an entry. A function a table
// holds can stay: with functions unmerged, only code that has the chunk's types makes the vtable
// or pointer that reaches it.
const chunkOf = new Map<string, string>();

for (const name of names.values()) {
  const [chunk, ...others] = named(name, "functions");

  if (chunk && others.length === 0 && !imported.has(name) && !pinned.has(name)) {
    chunkOf.set(name, chunk);
  }
}

// Why each candidate stayed in the primary module, for `WASM_SPLIT_REPORT`.
const kept = new Map<string, string>();

for (let changed = true; changed;) {
  changed = false;

  for (const [name, chunk] of chunkOf) {
    if (named(name, "entries").includes(chunk)) {
      continue;
    }

    const caller = (callers.get(name) ?? []).find((caller) => chunkOf.get(caller) !== chunk);

    if (exported.has(name) || caller) {
      kept.set(name, caller ? `called by ${caller}` : "exported");
      chunkOf.delete(name);
      changed = true;
    }
  }
}

// A function the rules do not name joins a chunk when only that chunk's code calls it, directly
// and never through a table or an export, so nothing outside the chunk can reach it. A candidate
// the pass above left out comes back the same way. Each chunk starts from every such function its
// code reaches and drops those something else calls, which keeps a recursive helper together with
// its callers.
const indirect = new Set(slotsAfter);
// A table holds a function the rules name for the chunk only through code that has its types.
const eligible = (name: string, chunk: string) =>
  !chunkOf.has(name) &&
  !imported.has(name) &&
  !pinned.has(name) &&
  !exported.has(name) &&
  (!indirect.has(name) || named(name, "functions").join() === chunk);

for (const chunk of chunks) {
  const joined = new Set<string>();
  const pending = [...chunkOf].filter(([, owner]) => owner === chunk).map(([name]) => name);

  for (let name = pending.pop(); name !== undefined; name = pending.pop()) {
    for (const callee of callees.get(name) ?? []) {
      if (eligible(callee, chunk) && !joined.has(callee)) {
        joined.add(callee);
        pending.push(callee);
      }
    }
  }

  for (let changed = true; changed;) {
    changed = false;

    for (const name of joined) {
      const outside = (callers.get(name) ?? []).some(
        (caller) => chunkOf.get(caller) !== chunk && !joined.has(caller),
      );

      if (outside) {
        joined.delete(name);
        changed = true;
      }
    }
  }

  for (const name of joined) {
    chunkOf.set(name, chunk);
  }
}

const members = new Map<string, string[]>(chunks.map((chunk) => [chunk, []]));

for (const [name, chunk] of chunkOf) {
  members.get(chunk)?.push(name);
}

if (process.env.WASM_SPLIT_REPORT) {
  writeFileSync(
    process.env.WASM_SPLIT_REPORT,
    [...kept].map(([name, reason]) => `${name}\n  ${reason}`).join("\n"),
  );
}

const manifest = join(tmpdir(), `takumi-split-${process.pid}.txt`);

writeFileSync(
  manifest,
  [...members].map(([chunk, names]) => [chunk, ...names].join("\n")).join("\n\n"),
);

const split = (input: string, output: string, prefix: string, ...flags: string[]) =>
  $`wasm-split --multi-split ${input} --manifest=${manifest} ${flags} -o ${output} --out-prefix=${prefix} --import-namespace=primary --placeholder-namespace-prefix=placeholder --export-prefix=${LINK}`;
// CI sets this to keep copies with function names for `twiggy`.
const namesFile = process.env.WASM_NAMES_OUT;

try {
  if (namesFile) {
    // A split that keeps names also names the exports it adds after each function, so the copies
    // with names come from a split of their own.
    const named = join(tmpdir(), `takumi-split-${process.pid}`);
    const base = namesFile.replace(/\.wasm$/, "");
    const copies = [
      { file: `${named}.wasm`, output: namesFile },
      ...chunks.map((chunk) => ({
        file: `${named}_${chunk}.wasm`,
        output: `${base}_${chunk}.wasm`,
      })),
    ];

    try {
      await split(primary, `${named}.wasm`, `${named}_`, "-g");

      await Promise.all(copies.map(({ file, output }) => optimizeWasm(file, optFlags, output)));
    } finally {
      for (const { file } of copies) {
        rmSync(file, { force: true });
      }
    }
  }

  await split(primary, primary, join(pkgDir, `${baseName}_`));
} finally {
  rmSync(manifest, { force: true });
}

const table = placeholderTable(readFileSync(chunkFile(firstChunk)));

const chunkFiles = chunks.map(chunkFile);

await Promise.all([primary, ...chunkFiles].map((file) => optimizeWasm(file, optFlags)));

const linkedModules = nameLinks(
  readFileSync(primary),
  chunkFiles.map((file) => readFileSync(file)),
  LINK,
);

for (const [index, file] of [primary, ...chunkFiles].entries()) {
  writeFileSync(file, linkedModules[index] ?? "");
}

// The glue instantiates the primary module, so it hands over the placeholders the chunks replace
// and the instance they load into. Each edit must match, or the build fails here.
const edits: [string, string][] = [
  [
    "const imports = __wbg_get_imports();",
    `const imports = { ...__wbg_get_imports(), ...chunkImports(${JSON.stringify(chunks)}, ${JSON.stringify(table)}) };`,
  ],
  [
    "function __wbg_finalize_init(instance, module) {",
    "function __wbg_finalize_init(instance, module) {\n    bindChunks(instance.exports);",
  ],
];
let source = readFileSync(glue, "utf8");

for (const [from, to] of edits) {
  if (!source.includes(from)) {
    throw new Error(`${glue} no longer contains ${JSON.stringify(from)}`);
  }

  source = source.replaceAll(from, to);
}

// wasm-bindgen ends each import's name in a 64-bit hash, which no compressor shrinks and both the
// glue and the binary hold.
const shortNames = new Map<string, string>();

writeFileSync(
  primary,
  renameImports(readFileSync(primary), `./${baseName}_bg.js`, (name) =>
    shortNames.getOrInsertComputed(name, () => `_${shortNames.size.toString(36)}`),
  ),
);

for (const [name, short] of shortNames) {
  const key = `        ${name}: function(`;

  if (!source.includes(key)) {
    throw new Error(`${glue} no longer defines ${name}`);
  }

  source = source.replace(key, `        ${short}: function(`);
}

// After wasm-bindgen's `@ts-self-types` directive, which has to open the file.
const lines = source.split("\n");

lines.splice(
  source.startsWith("/* @ts-self-types") ? 1 : 0,
  0,
  'import { bindChunks, chunkImports } from "../src/chunks";',
);
writeFileSync(glue, lines.join("\n"));

for (const [chunk, names] of members) {
  console.log(`${chunk}: ${names.length} functions`);
}
