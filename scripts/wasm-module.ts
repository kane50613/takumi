/** A cursor over a WebAssembly module's bytes. */
export class Reader {
  constructor(
    readonly bytes: Uint8Array,
    public offset = 0,
  ) {}

  get done(): boolean {
    return this.offset >= this.bytes.length;
  }

  byte(): number {
    const byte = this.bytes[this.offset++];

    if (byte === undefined) {
      throw new Error("unexpected end of WebAssembly module");
    }

    return byte;
  }

  skip(count: number): void {
    this.offset += count;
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

  /** The next length-prefixed run of bytes. */
  blob(): Uint8Array {
    const length = this.u32();
    const start = this.offset;

    this.offset += length;

    return this.bytes.subarray(start, this.offset);
  }

  name(): string {
    return new TextDecoder().decode(this.blob());
  }

  /** Each section's id and a reader over its contents. */
  *sections(): Generator<[number, Reader]> {
    this.offset = 8;

    while (!this.done) {
      yield [this.byte(), new Reader(this.blob())];
    }
  }
}

/** Copies what a reader passes over, except for the integers it replaces. */
class Rewriter {
  readonly output: number[] = [];
  #copied: number;

  constructor(readonly reader: Reader) {
    this.#copied = reader.offset;
  }

  u32(value: number): void {
    for (; value >= 0x80; value = Math.floor(value / 0x80)) {
      this.output.push((value % 0x80) | 0x80);
    }

    this.output.push(value);
  }

  blob(bytes: ArrayLike<number>): void {
    this.u32(bytes.length);

    for (let index = 0; index < bytes.length; index++) {
      this.output.push(bytes[index] ?? 0);
    }
  }

  /** Writes `replace(value)` over the integer under the cursor. */
  replace(replace: (value: number) => number): void {
    this.#copy();

    this.u32(replace(this.reader.u32()));
    this.#copied = this.reader.offset;
  }

  /** Leaves out the use of a local under the cursor. */
  omitUse(): void {
    this.#copy();

    this.reader.skip(1);
    this.reader.u32();
    this.#copied = this.reader.offset;
  }

  /** Writes a call over everything from `start` to the cursor. */
  call(start: number, index: number): void {
    this.#copy(start);
    this.output.push(0x10);
    this.u32(index);
    this.#copied = this.reader.offset;
  }

  finish(): number[] {
    this.#copy();

    return this.output;
  }

  #copy(end = this.reader.offset): void {
    for (let index = this.#copied; index < end; index++) {
      this.output.push(this.reader.bytes[index] ?? 0);
    }

    this.#copied = end;
  }
}

/** What to write over the immediates that carry no meaning of their own. */
type Rewrite = {
  function: (index: number) => number;
  local: (index: number) => number;
  label: (depth: number) => number;
  alignment: (log2: number) => number;
};

const KEEP: Rewrite = {
  function: (index) => index,
  local: (index) => index,
  label: (depth) => depth,
  alignment: (log2) => log2,
};

function memoryArgument(rewriter: Rewriter, rewrite: Rewrite): void {
  rewriter.replace((log2) => {
    // A larger value flags a memory index after it.
    if (log2 > 4) {
      throw new Error(`unsupported memory argument ${log2}`);
    }

    return rewrite.alignment(log2);
  });
  rewriter.reader.u32();
}

/** https://webassembly.github.io/spec/core/binary/instructions.html */
function instruction(rewriter: Rewriter, rewrite: Rewrite): number {
  const { reader } = rewriter;
  const opcode = reader.byte();

  if (opcode === 0x10 || opcode === 0x12 || opcode === 0xd2) {
    rewriter.replace(rewrite.function);
  } else if (opcode >= 0x20 && opcode <= 0x22) {
    rewriter.replace(rewrite.local);
  } else if (opcode === 0x11 || opcode === 0x13) {
    reader.u32();
    reader.u32();
  } else if (opcode === 0x0c || opcode === 0x0d) {
    rewriter.replace(rewrite.label);
  } else if (opcode === 0x0e) {
    for (let labels = reader.u32(); labels >= 0; labels--) {
      rewriter.replace(rewrite.label);
    }
  } else if (opcode === 0x1c) {
    reader.skip(reader.u32());
  } else if (opcode >= 0x28 && opcode <= 0x3e) {
    memoryArgument(rewriter, rewrite);
  } else if (opcode === 0x43) {
    reader.skip(4);
  } else if (opcode === 0x44) {
    reader.skip(8);
  } else if (
    (opcode >= 0x02 && opcode <= 0x04) ||
    (opcode >= 0x23 && opcode <= 0x26) ||
    (opcode >= 0x3f && opcode <= 0x42) ||
    opcode === 0xd0
  ) {
    reader.u32();
  } else if (opcode === 0xfc) {
    bulkInstruction(reader);
  } else if (opcode === 0xfd) {
    vectorInstruction(rewriter, rewrite);
  } else if (
    !(opcode <= 0x01 || opcode === 0x05 || opcode === 0x0b || opcode === 0x0f) &&
    !(opcode === 0x1a || opcode === 0x1b || opcode === 0xd1) &&
    !(opcode >= 0x45 && opcode <= 0xc4)
  ) {
    throw new Error(`unknown opcode 0x${opcode.toString(16)}`);
  }

  return opcode;
}

/** The saturating conversions and the bulk memory and table instructions. */
function bulkInstruction(reader: Reader): void {
  const opcode = reader.u32();

  if (opcode > 17) {
    throw new Error(`unknown opcode 0xfc ${opcode}`);
  }

  if (opcode >= 8) {
    reader.u32();
  }

  if (opcode === 8 || opcode === 10 || opcode === 12 || opcode === 14) {
    reader.u32();
  }
}

function vectorInstruction(rewriter: Rewriter, rewrite: Rewrite): void {
  const { reader } = rewriter;
  const opcode = reader.u32();

  // Above the fixed-width set are the relaxed instructions, which take no immediates either.
  if (opcode > 0x113) {
    throw new Error(`unknown opcode 0xfd ${opcode}`);
  }

  const lane = opcode >= 84 && opcode <= 91;

  if (opcode <= 11 || lane || opcode === 92 || opcode === 93) {
    memoryArgument(rewriter, rewrite);
  }

  if (opcode === 12 || opcode === 13) {
    reader.skip(16);
  } else if (lane || (opcode >= 21 && opcode <= 34)) {
    reader.skip(1);
  }
}

/** Passes a constant expression, such as a segment's offset. */
function expression(rewriter: Rewriter, rewrite: Rewrite): void {
  while (instruction(rewriter, rewrite) !== 0x0b) {}
}

export function skipExpression(reader: Reader): void {
  expression(new Rewriter(reader), KEEP);
}

/** Reads the types of the locals a body declares, which follow its parameters. */
function declaredLocals(reader: Reader): number[] {
  const types: number[] = [];

  for (let groups = reader.u32(); groups > 0; groups--) {
    const count = reader.u32();
    const type = reader.byte();

    for (let local = 0; local < count; local++) {
      types.push(type);
    }
  }

  return types;
}

function rewriteBody(body: Uint8Array, rewrite: Rewrite): number[] {
  const rewriter = new Rewriter(new Reader(body));

  declaredLocals(rewriter.reader);

  while (!rewriter.reader.done) {
    instruction(rewriter, rewrite);
  }

  return rewriter.finish();
}

function rewriteExports(section: Reader, rewrite: Rewrite): number[] {
  const rewriter = new Rewriter(section);

  for (let count = section.u32(); count > 0; count--) {
    section.blob();

    if (section.byte() === 0) {
      rewriter.replace(rewrite.function);
    } else {
      section.u32();
    }
  }

  return rewriter.finish();
}

/** The exports with the functions last, in the order of their indices under their `links` names. */
function linkedExports(section: Reader, links: ReadonlyMap<string, string>, rewrite: Rewrite) {
  const list = new Rewriter(new Reader(new Uint8Array()));
  const entries = readExports(section).map(({ name, kind, index }) => ({
    name: kind === 0 ? (links.get(name) ?? name) : name,
    kind,
    index: kind === 0 ? rewrite.function(index) : index,
  }));

  list.u32(entries.length);

  for (const { name, kind, index } of [
    ...entries.filter(({ kind }) => kind !== 0),
    ...entries.filter(({ kind }) => kind === 0).sort((a, b) => a.index - b.index),
  ]) {
    list.blob(Buffer.from(name));
    list.output.push(kind);
    list.u32(index);
  }

  return list.output;
}

function readExports(section: Reader): { name: string; kind: number; index: number }[] {
  return Array.from({ length: section.u32() }, () => ({
    name: section.name(),
    kind: section.byte(),
    index: section.u32(),
  }));
}

function rewriteGlobals(section: Reader, rewrite: Rewrite): number[] {
  const rewriter = new Rewriter(section);

  for (let count = section.u32(); count > 0; count--) {
    section.skip(2);
    expression(rewriter, rewrite);
  }

  return rewriter.finish();
}

function rewriteElements(section: Reader, rewrite: Rewrite): number[] {
  const rewriter = new Rewriter(section);

  for (let count = section.u32(); count > 0; count--) {
    const flags = section.u32();

    if (flags === 2 || flags === 6) {
      section.u32();
    }

    if (!(flags & 1)) {
      expression(rewriter, rewrite);
    }

    if (flags & 3) {
      section.byte();
    }

    for (let elements = section.u32(); elements > 0; elements--) {
      if (flags & 4) {
        expression(rewriter, rewrite);
      } else {
        rewriter.replace(rewrite.function);
      }
    }
  }

  return rewriter.finish();
}

/** An instruction that uses a local or changes where execution goes. */
export type Step = {
  opcode: number;
  /** The local a `local.get`, `local.set` or `local.tee` names, and where in the code it does. */
  local?: { index: number; offset: number };
  /** The blocks a branch can leave, counted outward from the innermost. */
  labels: number[];
};

export type FunctionCode = {
  /** The body with a zero for each local's index. */
  code: Uint8Array;
  parameters: number;
  /** The types of the parameters and of the locals after them. */
  types: number[];
  steps: Step[];
};

/** What to change when writing a module, which stays as it is otherwise. */
type Layout = {
  /** The functions as indices into `bodies`. */
  order?: readonly number[];
  /** The local to name at each use, for each body. */
  locals?: readonly (readonly number[])[];
  alignment?: Rewrite["alignment"];
  /**
   * New names for functions that link modules together. A module exports its functions in the order
   * of their indices, and imports the ones named here in the order they are listed.
   */
  links?: ReadonlyMap<string, string>;
};

/** An entry of an import section. */
type Import = {
  source: string;
  name: string;
  isFunction: boolean;
  /** Its kind and type, encoded. */
  description: Uint8Array;
};

/** A module's functions and the sections that refer to them, for writing it another way. */
export class WasmModule {
  readonly bodies: Uint8Array[] = [];
  readonly #bytes: Uint8Array;
  readonly #types: number[] = [];
  /** The encoded parameters and results of each type. */
  readonly #signatures: Uint8Array[] = [];
  #imports: Import[] = [];
  #imported = 0;

  constructor(bytes: Uint8Array) {
    this.#bytes = bytes;

    for (const [id, section] of new Reader(bytes).sections()) {
      if (id === 1) {
        for (let count = section.u32(); count > 0; count--) {
          if (section.byte() !== 0x60) {
            throw new Error("only function types are supported");
          }

          const start = section.offset;

          section.blob();
          section.blob();
          this.#signatures.push(section.bytes.subarray(start, section.offset));
        }
      } else if (id === 2) {
        this.#imports = readImports(section);
        this.#imported = this.#imports.filter(({ isFunction }) => isFunction).length;
      } else if (id === 3) {
        for (let count = section.u32(); count > 0; count--) {
          this.#types.push(section.u32());
        }
      } else if (id === 10) {
        for (let count = section.u32(); count > 0; count--) {
          this.bodies.push(section.blob());
        }
      }
    }
  }

  /** The names of the functions the module exports, in the order of their indices. */
  exportedFunctions(): string[] {
    for (const [id, section] of new Reader(this.#bytes).sections()) {
      if (id === 7) {
        return readExports(section)
          .filter(({ kind }) => kind === 0)
          .sort((a, b) => a.index - b.index)
          .map(({ name }) => name);
      }
    }

    return [];
  }

  /** Adds a function that takes `parameters` and returns nothing, and returns its index. */
  addProcedure(parameters: readonly number[], body: readonly number[]): number {
    const signature = Uint8Array.from([parameters.length, ...parameters, 0]);
    const type = this.#signatures.findIndex((bytes) => Buffer.compare(bytes, signature) === 0);

    if (type < 0) {
      throw new Error("no function has the signature of the one to add");
    }

    this.#types.push(type);

    return this.#imported + this.bodies.push(Uint8Array.from(body)) - 1;
  }

  /** Calls the function `replacement` gives, if any, instead of copying a constant length. */
  replaceCopies(replacement: (length: number) => number | undefined): void {
    for (const [index, body] of this.bodies.entries()) {
      const rewriter = new Rewriter(new Reader(body));
      const { reader } = rewriter;
      let constant: { start: number; value: number } | undefined;

      declaredLocals(reader);

      while (!reader.done) {
        const start = reader.offset;
        const opcode = instruction(rewriter, KEEP);

        if (opcode === 0xfc && body[start + 1] === 10 && constant) {
          const target = replacement(constant.value);

          if (target !== undefined) {
            rewriter.call(constant.start, target);
          }
        }

        constant =
          opcode === 0x41 ? { start, value: new Reader(body, start + 1).u32() } : undefined;
      }

      this.bodies[index] = Uint8Array.from(rewriter.finish());
    }
  }

  /** Names the local at each use of each body, and leaves out the uses without a name. */
  replaceUses(names: readonly (readonly (number | undefined)[])[]): void {
    for (const [index, body] of this.bodies.entries()) {
      const rewriter = new Rewriter(new Reader(body));
      const { reader } = rewriter;
      let use = 0;

      declaredLocals(reader);

      while (!reader.done) {
        const opcode = body[reader.offset] ?? 0;
        const isUse = opcode >= 0x20 && opcode <= 0x22;
        const name = isUse ? names[index]?.[use++] : undefined;

        if (isUse && name === undefined) {
          rewriter.omitUse();
        } else {
          instruction(rewriter, { ...KEEP, local: (local) => name ?? local });
        }
      }

      this.bodies[index] = Uint8Array.from(rewriter.finish());
    }
  }

  /** Each body without the immediates that depend on where functions are. */
  shapes(): Uint8Array[] {
    return this.bodies.map((body) =>
      Uint8Array.from(rewriteBody(body, { ...KEEP, function: () => 0, alignment: () => 0 })),
    );
  }

  /** The functions that call one with several results and do not take them. */
  ignoringResults(): number[] {
    // local.set, local.tee, drop, end and return.
    const takers = new Set([0x21, 0x22, 0x1a, 0x0b, 0x0f]);

    return this.bodies.flatMap((body, index) => {
      const rewriter = new Rewriter(new Reader(body));
      const { reader } = rewriter;
      let callee: number | undefined;

      declaredLocals(reader);

      while (!reader.done) {
        const called = callee;

        callee = undefined;

        const opcode = instruction(rewriter, {
          ...KEEP,
          function: (target) => (callee = target),
        });

        if (called !== undefined && this.#resultCount(called) > 1 && !takers.has(opcode)) {
          return [this.#imported + index];
        }
      }

      return [];
    });
  }

  #resultCount(index: number): number {
    const signature = this.#signatures[this.#types[index - this.#imported] ?? -1];

    if (!signature) {
      return 0;
    }

    const reader = new Reader(signature);

    reader.blob();

    return reader.blob().length;
  }

  functions(): FunctionCode[] {
    return this.bodies.map((body, index) => {
      const signature = new Reader(this.#signatures[this.#types[index] ?? 0] ?? new Uint8Array());
      const parameters = [...signature.blob()];
      const rewriter = new Rewriter(new Reader(body));
      const { reader } = rewriter;
      const types = [...parameters, ...declaredLocals(reader)];
      const steps: Step[] = [];

      while (!reader.done) {
        const step: Step = { opcode: 0, labels: [] };

        step.opcode = instruction(rewriter, {
          ...KEEP,
          local: (local) => {
            step.local = { index: local, offset: rewriter.output.length };

            return 0;
          },
          label: (depth) => {
            step.labels.push(depth);

            return depth;
          },
        });

        // Up to `0x13` are the control instructions, most of which move execution.
        if (step.local || step.opcode <= 0x13) {
          steps.push(step);
        }
      }

      return {
        code: Uint8Array.from(rewriter.finish()),
        parameters: parameters.length,
        types,
        steps,
      };
    });
  }

  write({
    order = [...this.bodies.keys()],
    locals,
    alignment = KEEP.alignment,
    links = new Map(),
  }: Layout): Uint8Array {
    const imports = linkedImports(this.#imports, links);
    const importedFunctions = this.#imports.filter(({ isFunction }) => isFunction);
    const moved = new Map([
      ...imports
        .filter(({ isFunction }) => isFunction)
        .map((entry, to): [number, number] => [importedFunctions.indexOf(entry), to]),
      ...order.map((from, to): [number, number] => [from + this.#imported, to + this.#imported]),
    ]);
    const rewrite: Rewrite = {
      ...KEEP,
      function: (index) => moved.get(index) ?? index,
      alignment,
    };
    const output = new Rewriter(new Reader(this.#bytes));

    output.reader.skip(8);
    output.finish();

    for (const [id, section] of new Reader(this.#bytes).sections()) {
      output.output.push(id);
      output.blob(this.#section(id, section, { order, locals, links, imports }, rewrite));
    }

    return Uint8Array.from(output.output);
  }

  #section(
    id: number,
    section: Reader,
    {
      order,
      locals,
      links,
      imports,
    }: Required<Pick<Layout, "order" | "links">> &
      Pick<Layout, "locals"> & { imports: readonly Import[] },
    rewrite: Rewrite,
  ): ArrayLike<number> {
    const list = new Rewriter(new Reader(new Uint8Array()));

    switch (id) {
      case 0:
      case 8:
        throw new Error(`section ${id} can refer to functions by index`);
      case 2:
        return encodeImports(imports, (entry) => links.get(entry.name) ?? entry.name);
      case 3:
        list.u32(order.length);

        for (const index of order) {
          list.u32(this.#types[index] ?? 0);
        }

        return list.output;
      case 6:
        return rewriteGlobals(section, rewrite);
      case 7:
        return links.size > 0
          ? linkedExports(section, links, rewrite)
          : rewriteExports(section, rewrite);
      case 9:
        return rewriteElements(section, rewrite);
      case 10:
        list.u32(order.length);

        for (const index of order) {
          const names = locals?.[index];
          const body = this.bodies[index] ?? new Uint8Array();
          let use = 0;

          list.blob(rewriteBody(body, { ...rewrite, local: (local) => names?.[use++] ?? local }));
        }

        return list.output;
      default:
        return section.bytes;
    }
  }
}

/** Gives the functions `bytes` imports from the module `source` the names `rename` returns. */
export function renameImports(
  bytes: Uint8Array,
  source: string,
  rename: (name: string) => string,
): Uint8Array {
  const output = new Rewriter(new Reader(bytes));

  output.reader.skip(8);
  output.finish();

  for (const [id, section] of new Reader(bytes).sections()) {
    output.output.push(id);
    output.blob(
      id === 2
        ? encodeImports(readImports(section), (entry) =>
            entry.source === source ? rename(entry.name) : entry.name,
          )
        : section.bytes,
    );
  }

  return Uint8Array.from(output.output);
}

function readImports(section: Reader): Import[] {
  return Array.from({ length: section.u32() }, () => {
    const source = section.name();
    const name = section.name();
    const start = section.offset;
    const isFunction = importedKind(section) === 0;

    return {
      source,
      name,
      isFunction,
      description: section.bytes.subarray(start, section.offset),
    };
  });
}

/** The imports with those `links` names moved last, in its order. */
function linkedImports(
  imports: readonly Import[],
  links: ReadonlyMap<string, string>,
): readonly Import[] {
  const ranks = new Map(links.keys().map((name, rank) => [name, rank]));
  const rank = ({ name, isFunction }: Import) => (isFunction ? (ranks.get(name) ?? -1) : -1);

  return imports.toSorted((a, b) => rank(a) - rank(b));
}

function encodeImports(imports: readonly Import[], name: (entry: Import) => string): number[] {
  const list = new Rewriter(new Reader(new Uint8Array()));

  list.u32(imports.length);

  for (const entry of imports) {
    list.blob(Buffer.from(entry.source));
    list.blob(Buffer.from(entry.isFunction ? name(entry) : entry.name));
    list.output.push(...entry.description);
  }

  return list.output;
}

/** Passes over what an import is, and returns its kind, `0` for a function. */
function importedKind(section: Reader): number {
  const kind = section.byte();

  if (kind === 0) {
    section.u32();
  } else if (kind === 3) {
    section.skip(2);
  } else {
    if (kind === 1) {
      section.byte();
    }

    const flags = section.byte();

    section.u32();

    if (flags & 1) {
      section.u32();
    }
  }

  return kind;
}
