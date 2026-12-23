import type { FunctionCode, Step } from "./wasm-module";

const GET = 0x20;
const SET = 0x21;

/** Instructions that run in order, with the locals they use. */
type Block = { uses: Use[]; next: Block[] };

type Use = {
  local: number;
  reads: boolean;
  range: number;
  /** The use right before this write that leaves the value it takes in another local. */
  source?: Use;
};

/** A `block`, `loop` or `if` around the current instruction. */
type Frame = { target: Block; end?: Block; otherwise?: Block };

/** The value of a lookup that finds one in every valid module. */
function known<Value>(value: Value | undefined): Value {
  if (value === undefined) {
    throw new Error("the code is not valid");
  }

  return value;
}

/** Splits the code into blocks, of which the first starts the function, and lists its uses. */
function blocksOf(steps: readonly Step[]): { blocks: Block[]; uses: Use[] } {
  const blocks: Block[] = [];
  const uses: Use[] = [];
  const open = (...from: Block[]): Block => {
    const block: Block = { uses: [], next: [] };

    for (const { next } of from) {
      next.push(block);
    }

    blocks.push(block);

    return block;
  };
  let current = open();
  const end = open();
  const frames: Frame[] = [{ target: end, end }];
  let value: { use: Use; offset: number } | undefined;

  for (const { opcode, local, labels } of steps) {
    for (const depth of labels) {
      current.next.push(known(frames.at(-1 - depth)).target);
    }

    // A zero stands for the index, so each use takes two bytes.
    const source = local && local.offset - (value?.offset ?? 0) === 2 ? value?.use : undefined;

    value = undefined;

    if (local) {
      const use: Use = { local: local.index, reads: opcode === GET, range: 0 };

      if (!use.reads) {
        use.source = source;
      }

      if (opcode !== SET) {
        value = { use, offset: local.offset };
      }

      current.uses.push(use);
      uses.push(use);
    } else if (opcode === 0x02) {
      const after = open();

      frames.push({ target: after, end: after });
    } else if (opcode === 0x03) {
      current = open(current);
      frames.push({ target: current });
    } else if (opcode === 0x04) {
      const after = open();

      frames.push({ target: after, end: after, otherwise: current });
      current = open(current);
    } else if (opcode === 0x05) {
      const frame = known(frames.at(-1));

      current.next.push(frame.target);
      current = open(known(frame.otherwise));
      frame.otherwise = undefined;
    } else if (opcode === 0x0b) {
      const { end: after, otherwise } = known(frames.pop());

      if (after) {
        current.next.push(after);
        otherwise?.next.push(after);
        current = after;
      }
    } else if (opcode === 0x0d) {
      current = open(current);
    } else if (opcode !== 0x01 && opcode !== 0x10 && opcode !== 0x11) {
      // The rest never reach the instruction after them.
      current = open();
    }
  }

  return { blocks, uses };
}

/** The locals whose values at the start of each block are read later. */
function liveIn(blocks: readonly Block[]): Map<Block, Set<number>> {
  const live = new Map(blocks.map((block) => [block, new Set<number>()]));
  const before = new Map<Block, Block[]>(blocks.map((block) => [block, []]));

  for (const block of blocks) {
    for (const next of block.next) {
      before.get(next)?.push(block);
    }
  }

  const pending = new Set(blocks.toReversed());

  for (const block of pending) {
    pending.delete(block);

    const locals = new Set<number>();

    for (const next of block.next) {
      for (const local of live.get(next) ?? []) {
        locals.add(local);
      }
    }

    for (const { local, reads } of block.uses.toReversed()) {
      if (reads) {
        locals.add(local);
      } else {
        locals.delete(local);
      }
    }

    // The set only grows, so its size tells whether it changed.
    if (locals.size > (live.get(block)?.size ?? 0)) {
      live.set(block, locals);

      for (const previous of before.get(block) ?? []) {
        pending.add(previous);
      }
    }
  }

  return live;
}

/** Numbers that can be merged into sets. */
export class Merges {
  readonly #parents: number[] = [];

  add(): number {
    return this.#parents.push(this.#parents.length) - 1;
  }

  find(member: number): number {
    let root = member;

    for (let parent = known(this.#parents[root]); parent !== root;) {
      const above = known(this.#parents[parent]);

      this.#parents[root] = above;
      root = parent;
      parent = above;
    }

    return root;
  }

  merge(a: number, b: number): void {
    this.#parents[this.find(a)] = this.find(b);
  }
}

/**
 * The stretches of a function in which a local holds one value, or the values that replace it on
 * the way to the same reads. Ranges that do not overlap can use the same local.
 */
export class LiveRanges {
  /** The range at each use of a local, in the order of the code. */
  readonly uses: readonly number[];
  /** The local of each range. */
  readonly locals: number[] = [];
  /** The ranges each range overlaps. */
  readonly overlaps: Set<number>[] = [];
  /** The ranges each range overlaps while they hold different values. */
  readonly conflicts: Set<number>[] = [];
  /** The uses that write a value nothing reads. */
  readonly unread: ReadonlySet<number>;
  /** The ranges on either side of each move from one local to another. */
  readonly moves: readonly (readonly [number, number])[];
  /** The ranges that start with an argument, which its parameter has to hold. */
  readonly arguments = new Set<number>();
  /** The ranges that start with the zero a declared local holds. */
  readonly zeros = new Set<number>();

  constructor({ steps, parameters }: Pick<FunctionCode, "steps" | "parameters">) {
    const { blocks, uses } = blocksOf(steps);
    const live = liveIn(blocks);
    const merges = new Merges();
    const starts = new Map(
      blocks.map((block) => [
        block,
        new Map([...(live.get(block) ?? [])].map((local) => [local, merges.add()])),
      ]),
    );

    for (const [block, start] of starts) {
      const values = new Map(start);

      for (const use of block.uses) {
        if (!use.reads) {
          values.set(use.local, merges.add());
        }

        use.range = known(values.get(use.local));
      }

      for (const next of block.next) {
        for (const [local, value] of starts.get(next) ?? []) {
          merges.merge(value, known(values.get(local)));
        }
      }
    }

    const numbers = new Map<number, number>();
    const range = (value: number, local: number): number =>
      numbers.getOrInsertComputed(merges.find(value), () => {
        this.overlaps.push(new Set());
        this.conflicts.push(new Set());

        return this.locals.push(local) - 1;
      });

    for (const use of uses) {
      use.range = range(use.range, use.local);
    }

    for (const [block, start] of starts) {
      for (const [local, value] of start) {
        start.set(local, range(value, local));
      }

      if (block === blocks[0]) {
        for (const [local, value] of start) {
          (local < parameters ? this.arguments : this.zeros).add(value);
        }
      }
    }

    const unread = new Set<Use>();

    for (const block of blocks) {
      this.#findOverlaps(block, starts, unread);
    }

    const first = starts.get(known(blocks[0]));

    for (const value of first?.values() ?? []) {
      this.#overlap(value, first?.values() ?? []);
    }

    this.uses = uses.map((use) => use.range);
    this.unread = new Set(uses.keys().filter((index) => unread.has(known(uses[index]))));
    this.moves = uses.flatMap((use) => (use.source ? [[use.source.range, use.range]] : []));
  }

  /** Whether every read sees the same values in both, whichever locals hold them. */
  matches(other: LiveRanges): boolean {
    return (
      this.locals.length === other.locals.length &&
      this.uses.every((range, use) => range === other.uses[use]) &&
      [...this.arguments].every(
        (range) => other.arguments.has(range) && this.locals[range] === other.locals[range],
      ) &&
      this.zeros.size === other.zeros.size &&
      [...this.zeros].every((range) => other.zeros.has(range))
    );
  }

  /** A range overlaps the ones still to be read where it gets a value. */
  #findOverlaps(
    { uses, next }: Block,
    starts: Map<Block, Map<number, number>>,
    unread: Set<Use>,
  ): void {
    const live = new Set(next.flatMap((block) => [...(starts.get(block)?.values() ?? [])]));

    for (const use of uses.toReversed()) {
      const { range, reads, source } = use;

      if (reads) {
        live.add(range);
      } else {
        if (!live.delete(range)) {
          unread.add(use);
        }

        this.#overlap(range, live, source?.range);
      }
    }
  }

  #overlap(range: number, others: Iterable<number>, source?: number): void {
    for (const other of others) {
      if (other !== range) {
        this.overlaps[range]?.add(other);
        this.overlaps[other]?.add(range);

        if (other !== source) {
          this.conflicts[range]?.add(other);
          this.conflicts[other]?.add(range);
        }
      }
    }
  }
}
