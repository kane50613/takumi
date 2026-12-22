import { LiveRanges } from "./wasm-live-ranges";
import type { FunctionCode, WasmModule } from "./wasm-module";

/** The code around a use that predicts its local, and how much that prediction counts. */
const LONG = { before: 6, after: 4, weight: 8 };
const SHORT = { before: 2, after: 2, weight: 2 };
/** Every pass after the first knows what the one before it chose for the rest of the module. */
const PASSES = 3;
const ROUNDS = 6;
/** The most ranges to move at once to make room for one. */
const LONGEST_CHAIN = 40;
/** The first index that takes two bytes, and the bits the second one costs. */
const TWO_BYTES = 128;
const SECOND_BYTE = 8;

/** The locals used where the code around them is the same. */
class Context {
  readonly counts = new Map<number, number>();
  #total = 0.5;

  add(local: number, count: number): void {
    this.counts.set(local, (this.counts.get(local) ?? 0) + count);
    this.#total += count;
  }

  share(local: number): number {
    return (this.counts.get(local) ?? 0) / this.#total;
  }
}

function contextAt(
  contexts: Map<number, Context>,
  code: Uint8Array,
  offset: number,
  { before, after }: typeof LONG,
): Context {
  // FNV-1a, with the high bits mixed into the low ones after each byte.
  let hash = 0x811c9dc5 ^ before;

  for (let index = offset - before; index <= offset + after; index++) {
    hash = Math.imul(hash ^ (code[index] ?? 0x100), 0x01000193);
    hash ^= hash >>> 13;
  }

  return contexts.getOrInsertComputed(hash, () => new Context());
}

/** The bits each local's index takes when nothing is known about the code around it. */
function indexBits(functions: readonly FunctionCode[]): number[] {
  const counts = Array.from({ length: 2 * TWO_BYTES }, () => 1);

  for (const { steps } of functions) {
    for (const { local } of steps) {
      if (local) {
        counts[local.index] = (counts[local.index] ?? 1) + 1;
      }
    }
  }

  const total = counts.reduce((sum, count) => sum + count, 0);

  return counts.map((count) => Math.log2(total / count));
}

/** The locals of one function, while its live ranges move between them. */
class Assignment {
  readonly #source: FunctionCode;
  readonly #ranges: LiveRanges;
  /** The local each range is in. */
  readonly #locals: number[];
  readonly #contexts: { range: number; long: Context; short: Context }[];

  constructor(source: FunctionCode, contexts: Map<number, Context>) {
    const { code, steps } = source;

    this.#source = source;
    this.#ranges = new LiveRanges(source);
    this.#locals = [...this.#ranges.locals];
    this.#contexts = steps
      .flatMap(({ local }) => local ?? [])
      .map(({ offset }, use) => ({
        range: this.#ranges.uses[use] ?? 0,
        long: contextAt(contexts, code, offset, LONG),
        short: contextAt(contexts, code, offset, SHORT),
      }));
  }

  /** The local at each use, after checking that every read still sees the same values. */
  names(): number[] {
    const names = this.#ranges.uses.map((range) => this.#locals[range] ?? 0);
    let use = 0;
    const steps = this.#source.steps.map((step) =>
      step.local ? { ...step, local: { ...step.local, index: names[use++] ?? 0 } } : step,
    );

    if (!this.#ranges.matches(new LiveRanges({ ...this.#source, steps }))) {
      throw new Error("moving a value to another local changed what a read sees");
    }

    return names;
  }

  /** Adds the uses to their contexts, or takes them back out with a count of -1. */
  count(count: number): void {
    for (const { range, long, short } of this.#contexts) {
      const local = this.#locals[range] ?? 0;

      long.add(local, count);
      short.add(local, count);
    }
  }

  /** Moves ranges to the locals that the rest of the module makes cheapest to compress. */
  improve(bits: readonly number[]): void {
    const { uses, saved } = this.#savings(bits);
    const mostUsed = [...uses.keys()]
      .filter((range) => !this.#ranges.arguments.has(range))
      .sort((a, b) => (uses[b] ?? 0) - (uses[a] ?? 0));

    for (let round = 0, moved = true; moved && round < ROUNDS; round++) {
      moved = false;

      for (const range of mostUsed) {
        while (this.#move(range, saved)) {
          moved = true;
        }
      }
    }
  }

  /** How often each range is used, and the bits each local would save it. */
  #savings(bits: readonly number[]): { uses: number[]; saved: Float64Array[] } {
    const { types } = this.#source;
    const uses = this.#locals.map(() => 0);
    const saved = uses.map(() => new Float64Array(types.length));

    for (const { range, long, short } of this.#contexts) {
      const row = saved[range];

      uses[range] = (uses[range] ?? 0) + 1;

      for (const local of new Set([...long.counts.keys(), ...short.counts.keys()])) {
        const seen = LONG.weight * long.share(local) + SHORT.weight * short.share(local);

        if (row && local < types.length) {
          row[local] = (row[local] ?? 0) + Math.log2(1 + seen * 2 ** (bits[local] ?? 0));
        }
      }
    }

    for (const [range, row] of saved.entries()) {
      for (const local of row.keys()) {
        const cost = (bits[local] ?? 0) + (local >= TWO_BYTES ? SECOND_BYTE : 0);

        row[local] = (row[local] ?? 0) - (uses[range] ?? 0) * cost;
      }
    }

    return { uses, saved };
  }

  /** Makes the best move for a range, if one saves anything. */
  #move(range: number, saved: readonly Float64Array[]): boolean {
    const from = this.#locals[range] ?? 0;
    const gain = (member: number, local: number): number =>
      (saved[member]?.[local] ?? 0) - (saved[member]?.[this.#locals[member] ?? 0] ?? 0);
    let best: { chain: number[]; to: number } | undefined;
    let most = 1e-6;

    for (const to of this.#source.types.keys()) {
      // A chain that saves bits has a member that does, which finds the same chain.
      const chain = gain(range, to) > 0 ? this.#chain(range, from, to) : undefined;
      const total = (chain ?? []).reduce(
        (sum, member) => sum + gain(member, this.#locals[member] === from ? to : from),
        0,
      );

      if (chain && total > most) {
        most = total;
        best = { chain, to };
      }
    }

    if (!best) {
      return false;
    }

    for (const member of best.chain) {
      this.#locals[member] = this.#locals[member] === from ? best.to : from;
    }

    return true;
  }

  /**
   * The ranges that have to trade the two locals for `range` to move, a Kempe chain, or nothing if
   * one of them cannot.
   */
  #chain(range: number, from: number, to: number): number[] | undefined {
    const chain = new Set([range]);

    for (const member of chain) {
      const other = this.#locals[member] === from ? to : from;

      if (chain.size > LONGEST_CHAIN || !this.#fits(member, other)) {
        return undefined;
      }

      for (const neighbor of this.#ranges.overlaps[member] ?? []) {
        if (this.#locals[neighbor] === other) {
          chain.add(neighbor);
        }
      }
    }

    return [...chain];
  }

  #fits(range: number, local: number): boolean {
    const { parameters, types } = this.#source;

    return (
      types[local] === types[this.#locals[range] ?? 0] &&
      !this.#ranges.arguments.has(range) &&
      !(this.#ranges.zeros.has(range) && local < parameters)
    );
  }
}

/**
 * The local to name at each use, so that similar code in different functions names the same ones
 * and Brotli finds longer matches.
 */
export function nameLocals(module: WasmModule): number[][] {
  const functions = module.functions();
  const bits = indexBits(functions);
  const contexts = new Map<number, Context>();
  const assignments = functions.map((source) => new Assignment(source, contexts));

  for (let pass = 0; pass < PASSES; pass++) {
    for (const assignment of assignments) {
      if (pass > 0) {
        assignment.count(-1);
      }

      assignment.improve(bits);
      assignment.count(1);
    }
  }

  return assignments.map((assignment) => assignment.names());
}
