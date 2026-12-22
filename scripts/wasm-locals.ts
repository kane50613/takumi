import type { LocalUses, WasmModule } from "./wasm-module";

/** The code around a use that predicts its local, and how much that prediction counts. */
const LONG = { before: 6, after: 4, weight: 8 };
const SHORT = { before: 2, after: 2, weight: 2 };
/** Every pass after the first knows what the one before it chose for the rest of the module. */
const PASSES = 3;
const SWAP_ROUNDS = 8;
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

type Use = { local: number; long: Context; short: Context };

function contextAt(
  contexts: Map<number, Context>,
  { code }: LocalUses,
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
function indexBits(functions: readonly LocalUses[]): number[] {
  const counts = Array.from({ length: 2 * TWO_BYTES }, () => 1);

  for (const { uses } of functions) {
    for (const { local } of uses) {
      counts[local] = (counts[local] ?? 1) + 1;
    }
  }

  const total = counts.reduce((sum, count) => sum + count, 0);

  return counts.map((count) => Math.log2(total / count));
}

/** A function whose locals are being renamed. */
class Renaming {
  /** Each local's new index. Parameters keep theirs. */
  readonly names: number[];
  readonly #parameters: number;
  readonly #declared: number[];
  readonly #uses: Use[];

  constructor(source: LocalUses, contexts: Map<number, Context>) {
    this.#parameters = source.parameters;
    this.#declared = source.declared;
    this.names = Array.from(
      { length: source.parameters + source.declared.length },
      (_, local) => local,
    );
    this.#uses = source.uses.map(({ local, offset }) => ({
      local,
      long: contextAt(contexts, source, offset, LONG),
      short: contextAt(contexts, source, offset, SHORT),
    }));
  }

  /** Adds the uses to their contexts, or takes them back out with a count of -1. */
  count(count: number): void {
    for (const { local, long, short } of this.#uses) {
      const name = this.names[local] ?? local;

      long.add(name, count);
      short.add(name, count);
    }
  }

  /** Picks the names that the rest of the module makes cheapest to compress. */
  choose(bits: readonly number[]): void {
    const saved = this.#saved(bits);
    const locals = this.#declared.map((_, index) => this.#parameters + index);

    // Locals of one type trade places, which leaves the declarations as they are.
    for (const group of Map.groupBy(locals, (local) => this.#type(local)).values()) {
      this.#assign(group, saved);
    }
  }

  #type(local: number): number | undefined {
    return this.#declared[local - this.#parameters];
  }

  /** The bits that giving a local a name saves, indexed by both. */
  #saved(bits: readonly number[]): Float64Array[] {
    const size = this.names.length;
    const saved = this.names.map(() => new Float64Array(size));
    const uses = new Float64Array(size);

    for (const { local, long, short } of this.#uses) {
      const row = saved[local];

      if (row === undefined || local < this.#parameters) {
        continue;
      }

      uses[local] = (uses[local] ?? 0) + 1;

      for (const name of new Set([...long.counts.keys(), ...short.counts.keys()])) {
        if (name >= this.#parameters && this.#type(name) === this.#type(local)) {
          const seen = LONG.weight * long.share(name) + SHORT.weight * short.share(name);

          row[name] = (row[name] ?? 0) + Math.log2(1 + seen * 2 ** (bits[name] ?? 0));
        }
      }
    }

    for (const [local, row] of saved.entries()) {
      for (const name of row.keys()) {
        const cost = (bits[name] ?? 0) + (name >= TWO_BYTES ? SECOND_BYTE : 0);

        row[name] = (row[name] ?? 0) - (uses[local] ?? 0) * cost;
      }
    }

    return saved;
  }

  #assign(group: readonly number[], saved: readonly Float64Array[]): void {
    const value = (local: number, name: number): number => saved[local]?.[name] ?? 0;

    for (let round = 0, swapped = true; swapped && round < SWAP_ROUNDS; round++) {
      swapped = false;

      for (const [index, a] of group.entries()) {
        for (const b of group.slice(index + 1)) {
          const nameA = this.names[a] ?? a;
          const nameB = this.names[b] ?? b;
          const gain = value(a, nameB) + value(b, nameA) - value(a, nameA) - value(b, nameB);

          if (gain > 1e-6) {
            this.names[a] = nameB;
            this.names[b] = nameA;
            swapped = true;
          }
        }
      }
    }
  }
}

/**
 * New indices for each function's locals, so that similar code in different functions names them
 * the same and Brotli finds longer matches.
 */
export function nameLocals(module: WasmModule): number[][] {
  const functions = module.localUses();
  const bits = indexBits(functions);
  const contexts = new Map<number, Context>();
  const renamings = functions.map((source) => new Renaming(source, contexts));

  for (let pass = 0; pass < PASSES; pass++) {
    for (const renaming of renamings) {
      if (pass > 0) {
        renaming.count(-1);
      }

      renaming.choose(bits);
      renaming.count(1);
    }
  }

  return renamings.map(({ names }) => names);
}
