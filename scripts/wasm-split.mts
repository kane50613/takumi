// Moves the code that only some outputs run out of a wasm-bindgen module into chunks loaded on
// first use, optimizes each module, and points the glue's imports at the chunks' placeholders.
// Splitting comes before wasm-opt, which would otherwise inline a chunk's entry into its caller.
// Usage: bun scripts/wasm-split.mts <pkg dir> <glue base name> <chunk rules> [wasm-opt flags...]
import { readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { $ } from "bun";

const [pkgDir, baseName, rulesFile, ...optFlags] = process.argv.slice(2);

if (!rulesFile) {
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

const primary = join(pkgDir, `${baseName}_bg.wasm`);
const glue = join(pkgDir, `${baseName}.js`);
/**
 * Each chunk, the path fragments of the functions it may take, such as `takumi_pdf::`, those of its
 * entries, which code outside the chunk calls once the chunk has loaded, and the wasm-opt flags it
 * adds.
 */
const rules: Record<string, { entries: string[]; functions: string[]; optimize?: string[] }> =
  JSON.parse(readFileSync(rulesFile, "utf8"));
const chunks = Object.keys(rules);
const chunkFile = (chunk: string) => join(pkgDir, `${baseName}_${chunk}.wasm`);

/** A cursor over a module's bytes. */
class Reader {
  constructor(
    readonly bytes: Uint8Array,
    public offset = 0,
  ) {}

  byte(): number {
    return this.bytes[this.offset++];
  }

  /** An unsigned LEB128 integer. */
  u32(): number {
    let value = 0;
    let shift = 0;
    let byte: number;

    do {
      byte = this.byte();
      value += (byte & 0x7f) * 2 ** shift;
      shift += 7;
    } while (byte & 0x80);

    return value;
  }

  name(): string {
    const length = this.u32();
    const name = new TextDecoder().decode(this.bytes.subarray(this.offset, this.offset + length));

    this.offset += length;

    return name;
  }

  /** Each section's id and a reader over its contents. */
  *sections(): Generator<[number, Reader]> {
    this.offset = 8;

    while (this.offset < this.bytes.length) {
      const id = this.byte();
      const size = this.u32();
      const end = this.offset + size;

      yield [id, new Reader(this.bytes.subarray(this.offset, end))];
      this.offset = end;
    }
  }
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

/** Skips a constant expression, such as a segment's offset. */
function skipExpression(reader: Reader): void {
  for (let opcode = reader.byte(); opcode !== 0x0b; opcode = reader.byte()) {
    // `ref.null` takes a type byte. `i32.const`, `i64.const`, `global.get`, and `ref.func` each take
    // one LEB128 immediate.
    if (opcode === 0xd0) {
      reader.byte();
    } else {
      reader.u32();
    }
  }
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

/** A function's name without the crate hashes, as in `takumi_pdf[0123abcd]::`, which change between builds. */
const pathOf = (name: string) => name.replaceAll(/\[[0-9a-f]+\]/g, "");

/** The chunks whose `fragments` of `kind` name a function. */
const named = (name: string, kind: "functions" | "entries") =>
  chunks.filter((chunk) => rules[chunk][kind].some((fragment) => pathOf(name).includes(fragment)));

/** The calls between `file`'s functions, and the functions it exports and imports, by name. */
async function callGraph(file: string) {
  const callers = new Map<string, string[]>();
  const callees = new Map<string, string[]>();
  const exported = new Set<string>();
  const imported = new Set<string>();
  const output = join(tmpdir(), `takumi-split-${process.pid}.wasm`);

  for (const line of (await $`wasm-opt ${file} --print-call-graph -o ${output}`.text()).split(
    "\n",
  )) {
    const call = /^\s*"(.+)" -> "(.+)";/.exec(line);

    if (call) {
      callers.set(call[2], [...(callers.get(call[2]) ?? []), call[1]]);
      callees.set(call[1], [...(callees.get(call[1]) ?? []), call[2]]);
    } else if (line.includes('fillcolor="gray"')) {
      exported.add(/^\s*"(.+)" \[/.exec(line)?.[1] ?? "");
    } else if (line.includes('fillcolor="turquoise"')) {
      imported.add(/^\s*"(.+)" \[/.exec(line)?.[1] ?? "");
    }
  }

  rmSync(output, { force: true });

  return { callers, callees, exported, imported };
}

/** The name of the function in each table slot of `bytes`. */
function slotNames(bytes: Uint8Array): string[] {
  const names = functionNames(bytes);

  return tableSlots(bytes).map((index) => names.get(index) ?? "");
}

// Rust builds a function per type it monomorphizes, so identical bodies repeat across the outputs.
// Binaryen keeps one of each, and a function that takes over another takes its callers and its
// table slots too. Callers stay in view of the rules below, but a slot is not: a function that
// took over the slot of one the rules give another home would load its chunk on whatever render
// calls through that slot, so it stays in the primary module.
const slotsBefore = slotNames(readFileSync(primary));
const callersBefore = (await callGraph(primary)).callers;

await $`wasm-opt ${primary} -g --duplicate-function-elimination -o ${primary}`;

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
  $`wasm-split --multi-split ${input} --manifest=${manifest} ${flags} -o ${output} --out-prefix=${prefix} --import-namespace=primary --placeholder-namespace-prefix=placeholder --export-prefix=split.`;
const optimize = (file: string, names: string, flags: readonly string[] = []) =>
  $`bun ${join(import.meta.dir, "wasm-opt.mts")} ${file} ${optFlags} ${flags}`.env({
    ...process.env,
    WASM_NAMES_OUT: names,
  });
// CI sets this to keep copies with function names for `twiggy`.
const namesFile = process.env.WASM_NAMES_OUT;

try {
  if (namesFile) {
    // A split that keeps names also names the exports it adds after each function, so the copies
    // with names come from a split of their own.
    const named = join(tmpdir(), `takumi-split-${process.pid}`);

    await split(primary, `${named}.wasm`, `${named}_`, "-g");

    for (const [file, copy, flags] of [
      [`${named}.wasm`, namesFile, []] as const,
      ...chunks.map(
        (chunk) =>
          [
            `${named}_${chunk}.wasm`,
            namesFile.replace(/\.wasm$/, `_${chunk}.wasm`),
            rules[chunk].optimize,
          ] as const,
      ),
    ]) {
      await optimize(file, copy, flags);
      rmSync(file, { force: true });
    }
  }

  await split(primary, primary, join(pkgDir, `${baseName}_`));
} finally {
  rmSync(manifest, { force: true });
}

const table = placeholderTable(readFileSync(chunkFile(chunks[0])));

await optimize(primary, "");

for (const chunk of chunks) {
  await optimize(chunkFile(chunk), "", rules[chunk].optimize);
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

// After wasm-bindgen's `@ts-self-types` directive, which has to open the file.
const lines = source.split("\n");

lines.splice(
  lines[0].startsWith("/* @ts-self-types") ? 1 : 0,
  0,
  'import { bindChunks, chunkImports } from "../src/chunks";',
);
writeFileSync(glue, lines.join("\n"));

for (const [chunk, names] of members) {
  console.log(`${chunk}: ${names.length} functions`);
}
