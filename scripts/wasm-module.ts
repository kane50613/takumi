/** A cursor over a WebAssembly module's bytes. */
class Reader {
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

  finish(): number[] {
    this.#copy();

    return this.output;
  }

  #copy(): void {
    for (; this.#copied < this.reader.offset; this.#copied++) {
      this.output.push(this.reader.bytes[this.#copied] ?? 0);
    }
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

  if (opcode === 8 || opcode === 9) {
    throw new Error("memory.init and data.drop refer to data segments by index");
  }

  if (opcode > 17) {
    throw new Error(`unknown opcode 0xfc ${opcode}`);
  }

  if (opcode >= 8) {
    reader.u32();
  }

  if (opcode === 10 || opcode === 12 || opcode === 14) {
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

/** Short zero runs compress better than the headers and addresses of separate segments. */
function mergeData(section: Reader) {
  const segments: { header: Uint8Array; bytes: number[] }[] = [];
  let end = 0;
  for (let count = section.u32(); count > 0; count--) {
    const start = section.offset;
    if (section.u32() !== 0 || section.byte() !== 0x41) {
      throw new Error("expected active data at a constant offset in memory zero");
    }
    const address = section.u32();
    if ((section.bytes[section.offset - 1] ?? 0) & 0x40 || section.byte() !== 0x0b) {
      throw new Error("expected a nonnegative i32.const offset");
    }

    const gap = address - end;
    if (gap < 0) {
      throw new Error("expected ordered, non-overlapping data segments");
    }

    let segment = segments.at(-1);
    if (!segment || gap > 64) {
      // Keep the signed LEB128 encoding of i32.const.
      segment = { header: section.bytes.subarray(start, section.offset), bytes: [] };
      segments.push(segment);
    } else {
      segment.bytes.push(...new Uint8Array(gap));
    }
    const bytes = section.blob();
    end = address + bytes.length;
    for (const byte of bytes) {
      segment.bytes.push(byte);
    }
  }

  const data = new Rewriter(new Reader(new Uint8Array()));
  data.u32(segments.length);
  const count = data.output.slice();
  for (const { header, bytes } of segments) {
    data.output.push(...header);
    data.blob(bytes);
  }
  return { count, bytes: data.output };
}

/** What to change when writing a module, which stays as it is otherwise. */
type Layout = {
  /** The functions as indices into `bodies`. */
  order?: readonly number[];
  /** The local to name at each use, for each body. */
  locals?: readonly (readonly number[])[];
  alignment?: Rewrite["alignment"];
  mergeSegments?: boolean;
};

/** A module's functions and the sections that refer to them, for writing it another way. */
export class WasmModule {
  readonly bodies: Uint8Array[] = [];
  readonly #bytes: Uint8Array;
  readonly #types: number[] = [];
  /** The encoded parameters and results of each type. */
  readonly #signatures: Uint8Array[] = [];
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
        for (let count = section.u32(); count > 0; count--) {
          section.blob();
          section.blob();
          const kind = importedKind(section);
          if (kind === 2) {
            throw new Error("imported memory may have nonzero data between segments");
          }
          if (kind === 0) {
            this.#imported++;
          }
        }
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

  /** Each body without the immediates that depend on where functions are. */
  shapes(): Uint8Array[] {
    return this.bodies.map((body) =>
      Uint8Array.from(rewriteBody(body, { ...KEEP, function: () => 0, alignment: () => 0 })),
    );
  }

  /** Each body's position-independent shape alongside the function indices it references. */
  shapesAndCalls(): { shapes: Uint8Array[]; calls: number[][] } {
    const shapes: Uint8Array[] = [];
    const calls: number[][] = [];

    for (const body of this.bodies) {
      const targets: number[] = [];

      shapes.push(
        Uint8Array.from(
          rewriteBody(body, {
            ...KEEP,
            function: (index) => {
              targets.push(index);
              return 0;
            },
            alignment: () => 0,
          }),
        ),
      );
      calls.push(targets);
    }

    return { shapes, calls };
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

  /** twiggy reads only the function names. Local names no longer describe the rewritten code. */
  withNames(bytes: Uint8Array, names: Map<number, Uint8Array>, order: number[]): Uint8Array {
    const list = new Rewriter(new Reader(new Uint8Array()));
    const entries = [
      ...Array.from({ length: this.#imported }, (_, i) => i),
      ...order.map((i) => i + this.#imported),
    ];
    list.u32(names.size);
    for (const [index, original] of entries.entries()) {
      const name = names.get(original);
      if (name) {
        list.u32(index);
        list.blob(name);
      }
    }
    const section = new Rewriter(new Reader(new Uint8Array()));
    section.blob(Buffer.from("name"));
    section.output.push(1);
    section.blob(list.output);
    const output = new Rewriter(new Reader(bytes));
    output.reader.skip(bytes.length);
    output.finish();
    output.output.push(0);
    output.blob(section.output);
    return Uint8Array.from(output.output);
  }

  write({
    order = [...this.bodies.keys()],
    locals,
    alignment = KEEP.alignment,
    mergeSegments = false,
  }: Layout): Uint8Array {
    const moved = new Map(
      order.map((from, to): [number, number] => [from + this.#imported, to + this.#imported]),
    );
    const rewrite: Rewrite = {
      ...KEEP,
      function: (index) => moved.get(index) ?? index,
      alignment,
    };
    const output = new Rewriter(new Reader(this.#bytes));

    output.reader.skip(8);
    output.finish();

    const sections = [...new Reader(this.#bytes).sections()];
    const payload = mergeSegments && sections.find(([id]) => id === 11)?.[1];
    const data = payload && mergeData(payload);
    for (const [id, section] of sections) {
      output.output.push(id);
      if (data && (id === 11 || id === 12)) {
        output.blob(id === 11 ? data.bytes : data.count);
        continue;
      }
      output.blob(this.#section(id, section, { order, locals }, rewrite));
    }

    return Uint8Array.from(output.output);
  }

  #section(
    id: number,
    section: Reader,
    { order, locals }: Layout & { order: readonly number[] },
    rewrite: Rewrite,
  ): ArrayLike<number> {
    const list = new Rewriter(new Reader(new Uint8Array()));

    switch (id) {
      case 0:
      case 8:
        throw new Error(`section ${id} can refer to functions by index`);
      case 3:
        list.u32(order.length);

        for (const index of order) {
          list.u32(this.#types[index] ?? 0);
        }

        return list.output;
      case 6:
        return rewriteGlobals(section, rewrite);
      case 7:
        return rewriteExports(section, rewrite);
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

/** Separate the name section before rewriting function indices. */
export function splitNames(input: Uint8Array) {
  const names = new Map<number, Uint8Array>();
  const output = new Rewriter(new Reader(input));
  output.reader.skip(8);
  output.finish();
  for (const [id, section] of new Reader(input).sections()) {
    if (id !== 0) {
      output.output.push(id);
      output.blob(section.bytes);
    } else if (Buffer.from(section.blob()).toString() === "name") {
      while (!section.done) {
        const kind = section.byte();
        const map = new Reader(section.blob());
        if (kind === 1) {
          for (let count = map.u32(); count > 0; count--) {
            names.set(map.u32(), map.blob());
          }
        }
      }
    }
  }
  return { bytes: Uint8Array.from(output.output), names };
}
