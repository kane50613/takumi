import { shareCopies } from "./wasm-copies";
import { nameLocals } from "./wasm-locals";
import { WasmModule } from "./wasm-module";
import { removeMoves } from "./wasm-moves";

/** The bytes per sequence two functions can share. Shorter ones match unrelated code. */
const SEQUENCE = 6;
/** Sequences more functions than this share say little about which ones belong together. */
const COMMON = 1000;
/** How many of the functions before it a function is compared to, each weighted less than the next. */
const NEIGHBORS = 8;
const NEIGHBOR_WEIGHT = 0.8;
/** Keeps a function of a few sequences from matching everything. */
const SMALL = 20;

function sequences(shape: Uint8Array): Set<number> {
  const hashes = new Set<number>();

  for (let start = 0; start + SEQUENCE <= shape.length; start++) {
    // FNV-1a, then a mix of the high bits into the low ones.
    let hash = 0x811c9dc5;

    for (let offset = 0; offset < SEQUENCE; offset++) {
      hash = Math.imul(hash ^ (shape[start + offset] ?? 0), 0x01000193);
    }

    hash = Math.imul(hash ^ (hash >>> 15), 0x85ebca6b);
    hashes.add((hash ^ (hash >>> 13)) >>> 0);
  }

  return hashes;
}

/**
 * An order that puts each function after the ones it shares the most code with. Brotli spends fewer
 * bits on a match that is closer, and its statistics fit a run of similar functions better.
 */
function similarityOrder(shapes: readonly Uint8Array[]): number[] {
  const own = shapes.map(sequences);
  const sharing = new Map<number, number[]>();

  for (const [index, hashes] of own.entries()) {
    for (const hash of hashes) {
      sharing.getOrInsertComputed(hash, () => []).push(index);
    }
  }

  for (const [hash, functions] of sharing) {
    if (functions.length < 2 || functions.length > COMMON) {
      sharing.delete(hash);
    }
  }

  const smallestFirst = shapes
    .keys()
    .toArray()
    .sort((a, b) => (shapes[a]?.length ?? 0) - (shapes[b]?.length ?? 0));
  const order: number[] = [];
  const placed = new Set<number>();

  const closest = (): number | undefined => {
    const scores = new Map<number, number>();
    let weight = 1;

    for (const neighbor of order.slice(-NEIGHBORS).reverse()) {
      for (const hash of own[neighbor] ?? []) {
        const functions = sharing.get(hash) ?? [];
        const score = weight / Math.log2(1 + functions.length);

        for (const index of functions) {
          if (!placed.has(index)) {
            scores.set(index, (scores.get(index) ?? 0) + score);
          }
        }
      }

      weight *= NEIGHBOR_WEIGHT;
    }

    let best: number | undefined;
    let highest = 0;

    for (const [index, score] of scores) {
      const relative = score / ((own[index]?.size ?? 0) + SMALL);

      if (relative > highest) {
        highest = relative;
        best = index;
      }
    }

    return best;
  };

  for (const start of smallestFirst) {
    for (let next: number | undefined = start; next !== undefined; next = closest()) {
      if (placed.has(next)) {
        break;
      }

      placed.add(next);
      order.push(next);
    }
  }

  return order;
}

/**
 * Rewrites an optimized module so it compresses better. The code runs the same: an alignment is a
 * hint engines may ignore, and nothing outside a module refers to a function by its index or
 * outside a function to a local by its own.
 */
export function rewriteForCompression(bytes: Uint8Array): Uint8Array {
  const module = new WasmModule(bytes);

  if (Buffer.compare(module.write({}), bytes) !== 0) {
    throw new Error("the module does not survive being read and written back");
  }

  shareCopies(module);
  removeMoves(module);

  const aligned = new WasmModule(module.write({ alignment: () => 0 }));
  const renamed = new WasmModule(aligned.write({ locals: nameLocals(aligned) }));

  return renamed.write({ order: similarityOrder(renamed.shapes()) });
}

/**
 * Renames the functions `core` exports to `chunks` in the order of their indices, so one entry
 * after another differs in its last bytes alone. `prefix` starts each name that may change.
 */
export function nameLinks(
  core: Uint8Array,
  chunks: readonly Uint8Array[],
  prefix: string,
): Uint8Array[] {
  const modules = [core, ...chunks].map((bytes) => new WasmModule(bytes));
  const linked = modules[0]?.exportedFunctions().filter((name) => name.startsWith(prefix)) ?? [];

  // Two characters from `@` on, the last of 32.
  if (linked.length > 32 * 63) {
    throw new Error(`${linked.length} links need longer names`);
  }

  const links = new Map(
    linked.map((name, index) => [
      name,
      prefix + String.fromCharCode(64 + (index >> 5), 64 + (index & 31)),
    ]),
  );

  return modules.map((module) => module.write({ links }));
}
