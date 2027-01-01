import { nameLocals } from "./wasm-locals";
import { WasmModule, splitNames } from "./wasm-module";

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

function sharedSequences(shapes: readonly Uint8Array[], encoded?: readonly Uint8Array[]) {
  const own = shapes.map((shape, index) => {
    const hashes = sequences(shape);
    const body = encoded?.[index];

    // Keep stable instruction matches and literal byte matches in distinct namespaces.
    if (body) {
      for (const hash of sequences(body)) {
        hashes.add(hash + 2 ** 32);
      }
    }
    return hashes;
  });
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

  return { own, sharing };
}

type Fanout = { live: number[]; count: number };

/**
 * An order that puts each function after the ones it shares the most code with. Brotli spends fewer
 * bits on a match that is closer, and its statistics fit a run of similar functions better.
 */
function similarityOrder(shapes: readonly Uint8Array[]): number[] {
  const { own, sharing } = sharedSequences(shapes);

  const smallestFirst = shapes
    .keys()
    .toArray()
    .sort((a, b) => (shapes[a]?.length ?? 0) - (shapes[b]?.length ?? 0));
  const order: number[] = [];
  const placed = new Uint8Array(shapes.length);
  const scores = new Float64Array(shapes.length);
  const scored: number[] = [];
  const fanouts = new Map(
    [...sharing].map(([hash, live]): [number, Fanout] => [hash, { live, count: live.length }]),
  );
  const recent: Fanout[][] = [];
  const relativeSizes = Float64Array.from(own, (hashes) => hashes.size + SMALL);
  const logCounts = Float64Array.from({ length: COMMON + 1 }, (_, count) => Math.log2(1 + count));

  const closest = (): number | undefined => {
    let weight = 1;

    for (let i = recent.length - 1; i >= 0; i--) {
      for (const { live, count } of recent[i] ?? []) {
        const score = weight / (logCounts[count] ?? 1);

        for (const index of live) {
          const previous = scores[index] ?? 0;
          if (previous === 0) {
            scored.push(index);
          }
          scores[index] = previous + score;
        }
      }

      weight *= NEIGHBOR_WEIGHT;
    }

    let best: number | undefined;
    let highest = 0;

    for (const index of scored) {
      const relative = (scores[index] ?? 0) / (relativeSizes[index] ?? SMALL);

      scores[index] = 0;

      if (relative > highest) {
        highest = relative;
        best = index;
      }
    }

    scored.length = 0;
    return best;
  };

  for (const start of smallestFirst) {
    for (let next: number | undefined = start; next !== undefined; next = closest()) {
      if (placed[next]) {
        break;
      }

      placed[next] = 1;
      order.push(next);
      const lists: Fanout[] = [];
      for (const hash of own[next] ?? []) {
        const matching = fanouts.get(hash);
        if (matching) {
          const index = matching.live.indexOf(next);
          if (index >= 0) {
            matching.live.splice(index, 1);
          }
          lists.push(matching);
        }
      }
      recent.push(lists);
      if (recent.length > NEIGHBORS) {
        recent.shift();
      }
    }
  }

  return order;
}

/** A 24 KiB window improved gzip while preserving most Brotli locality in both modules. */
const GZIP_WINDOW = 24 * 1024;

/** Ranks functions by their shared bytes in an approximate DEFLATE window. */
function gzipOrder(module: WasmModule): number[] {
  const { bodies } = module;
  const { own, sharing } = sharedSequences(module.shapes(), bodies);
  const smallestFirst = bodies
    .keys()
    .toArray()
    .sort((a, b) => (bodies[a]?.length ?? 0) - (bodies[b]?.length ?? 0));
  const order: number[] = [];
  const placed = new Set<number>();
  const occurrences = new Map<number, number>();
  const scores = new Map<number, { count: number; weight: number }>();
  let oldest = 0;
  let smallest = 0;
  let windowBytes = 0;

  function update(index: number, change: 1 | -1) {
    for (const hash of own[index] ?? []) {
      const matching = sharing.get(hash);
      if (!matching) {
        continue;
      }
      const count = occurrences.get(hash) ?? 0;
      const next = count + change;
      if (next === 0) {
        occurrences.delete(hash);
      } else {
        occurrences.set(hash, next);
      }
      if ((count === 0) === (next === 0)) {
        continue;
      }
      const weight = change / Math.log2(1 + matching.length);
      for (const other of matching) {
        if (placed.has(other)) {
          continue;
        }
        const score = scores.get(other) ?? { count: 0, weight: 0 };
        score.count += change;
        score.weight += weight;
        if (score.count === 0) {
          scores.delete(other);
        } else {
          scores.set(other, score);
        }
      }
    }
  }

  while (order.length < bodies.length) {
    let next: number | undefined;
    let best = 0;
    for (const [index, score] of scores) {
      const relative = score.weight / ((own[index]?.size ?? 0) + SMALL);
      if (relative > best) {
        next = index;
        best = relative;
      }
    }
    if (next === undefined) {
      while (smallest < smallestFirst.length) {
        const candidate = smallestFirst[smallest++];
        if (candidate !== undefined && !placed.has(candidate)) {
          next = candidate;
          break;
        }
      }
    }
    if (next === undefined) {
      throw new Error("gzip function order is incomplete");
    }
    placed.add(next);
    scores.delete(next);
    order.push(next);
    windowBytes += bodies[next]?.length ?? 0;
    update(next, 1);
    while (windowBytes > GZIP_WINDOW && oldest < order.length - 1) {
      const expired = order[oldest++];
      if (expired === undefined) {
        throw new Error("missing function in gzip window");
      }
      windowBytes -= bodies[expired]?.length ?? 0;
      update(expired, -1);
    }
  }

  return order;
}

/**
 * Rewrites an optimized module so it compresses better. The code runs the same: an alignment is a
 * hint engines may ignore, and nothing outside a module refers to a function by its index or
 * outside a function to a local by its own.
 */
export function rewriteForCompression(input: Uint8Array, forGzip = false) {
  const { bytes, names } = splitNames(input);
  const module = new WasmModule(bytes);

  if (Buffer.compare(module.write({}), bytes) !== 0) {
    throw new Error("the module does not survive being read and written back");
  }

  const aligned = new WasmModule(module.write({ alignment: () => 0 }));
  const renamed = new WasmModule(aligned.write({ locals: nameLocals(aligned) }));
  const order = similarityOrder(renamed.shapes());
  const same = (a: WasmModule, b: WasmModule) =>
    a.bodies.every((body, i) => Buffer.compare(body, b.bodies[i] ?? new Uint8Array()) === 0);

  if (
    same(aligned, module) ||
    same(renamed, aligned) ||
    order.every((index, i) => index === i) ||
    new Set(order).size !== renamed.bodies.length
  ) {
    throw new Error("WASM alignment, local renaming or function ordering did not apply");
  }
  let output = renamed.write({ order });
  let namedOrder = order;
  if (forGzip) {
    const canonical = new WasmModule(output);
    const grouped = gzipOrder(canonical);
    output = canonical.write({ order: grouped, mergeSegments: true });
    namedOrder = grouped.map((index) => {
      const original = order[index];
      if (original === undefined) {
        throw new Error("missing function in canonical order");
      }
      return original;
    });
  }
  return {
    output,
    named: () => {
      if (!names.size) {
        throw new Error("missing function names");
      }
      return renamed.withNames(output, names, namedOrder);
    },
  };
}
