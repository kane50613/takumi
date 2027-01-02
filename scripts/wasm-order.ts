import { nameLocals } from "./wasm-locals";
import { WasmModule, splitNames } from "./wasm-module";

/** The bytes per sequence two functions can share. Shorter ones match unrelated code. */
const SEQUENCE = 6;
/** Sequences more functions than this share say little about which ones belong together. */
const COMMON = 3000;
/** Keeps a function of a few sequences from matching everything. */
const SMALL = 20;
/** Sublinear size damping avoids preferring tiny functions over larger high-overlap matches. */
const SIZE_EXPONENT = 0.74;
/** DEFLATE's 32 KiB sliding window; functions larger than this cannot benefit from neighbors. */
const DEFLATE_WINDOW = 32 * 1024;
/**
 * Nested recency tiers score matches across the full DEFLATE window while keeping near-identical
 * twins adjacent for short DEFLATE distances and Brotli's local context models.
 */
const TIERS = [
  { bytes: DEFLATE_WINDOW, weight: 1 },
  { bytes: 8 * 1024, weight: 0.6 },
  { bytes: 2 * 1024, weight: 1.2 },
] as const;

/** Bucket relocation consolidates stranded micro-clusters into 32 KiB DEFLATE windows. */
const BUCKET_BYTES = 24 * 1024;
const MAX_BUCKET_BYTES = 31 * 1024;
const RELOCATE_ROUNDS = 4;
const MIN_GAIN_RATIO = 1.18;
const TWIN_OVERLAP = 0.16;
const MAX_GROUP_BYTES = 8 * 1024;
const MAX_MOVABLE_GROUP_BYTES = 10 * 1024;
const NEIGHBOR_BUCKET_WEIGHT = 0.35;

type FeatureIndex = {
  count: number;
  sizes: Int32Array;
  ownSizes: Int32Array;
  featureOffsets: Int32Array;
  featureIds: Int32Array;
  postingOffsets: Int32Array;
  postingItems: Int32Array;
  featureWeights: Float64Array;
  featureCount: number;
};

type MicroCluster = {
  functions: number[];
  bytes: number;
  features: number[];
};

function hashBytes(bytes: Uint8Array): number {
  let hash = 0x811c9dc5;

  for (let index = 0; index < bytes.length; index++) {
    hash = Math.imul(hash ^ (bytes[index] ?? 0), 0x01000193);
  }

  return (hash ^ (hash >>> 16)) >>> 0;
}

function addSequences(
  bytes: Uint8Array,
  namespace: number,
  seen: Set<number>,
  frequencies: Map<number, number>,
): void {
  for (let start = 0; start + SEQUENCE <= bytes.length; start++) {
    // FNV-1a, then a mix of the high bits into the low ones.
    let hash = 0x811c9dc5;

    for (let offset = 0; offset < SEQUENCE; offset++) {
      hash = Math.imul(hash ^ (bytes[start + offset] ?? 0), 0x01000193);
    }

    hash = Math.imul(hash ^ (hash >>> 15), 0x85ebca6b);
    const key = ((hash ^ (hash >>> 13)) >>> 0) * 4 + namespace;

    if (!seen.has(key)) {
      seen.add(key);
      frequencies.set(key, (frequencies.get(key) ?? 0) + 1);
    }
  }
}

function buildFeatureIndex(
  shapes: readonly Uint8Array[],
  bodies?: readonly Uint8Array[],
  calls?: readonly (readonly number[])[],
): FeatureIndex {
  const count = shapes.length;
  const own: number[][] = Array.from({ length: count }, () => []);
  const frequencies = new Map<number, number>();

  for (let index = 0; index < count; index++) {
    const seen = new Set<number>();
    const shape = shapes[index];

    if (shape) {
      addSequences(shape, 0, seen, frequencies);
    }

    const body = bodies?.[index];
    if (body) {
      addSequences(body, 1, seen, frequencies);
    }

    const targets = calls?.[index];
    if (targets) {
      for (const target of targets) {
        const key = target * 4 + 2;
        if (!seen.has(key)) {
          seen.add(key);
          frequencies.set(key, (frequencies.get(key) ?? 0) + 1);
        }
      }
    }

    own[index] = [...seen];
  }

  const keyToId = new Map<number, number>();
  let featureCount = 0;

  for (const [key, frequency] of frequencies) {
    if (frequency >= 2 && frequency <= COMMON) {
      keyToId.set(key, featureCount++);
    }
  }

  const featureOffsets = new Int32Array(count + 1);
  const featureCounts = new Int32Array(featureCount);
  const ownSizes = new Int32Array(count);

  for (let index = 0; index < count; index++) {
    const keys = own[index] ?? [];
    ownSizes[index] = keys.length;
    let kept = 0;

    for (const key of keys) {
      const id = keyToId.get(key);
      if (id !== undefined) {
        kept++;
        featureCounts[id] = (featureCounts[id] ?? 0) + 1;
      }
    }

    featureOffsets[index + 1] = (featureOffsets[index] ?? 0) + kept;
  }

  const featureIds = new Int32Array(featureOffsets[count] ?? 0);

  for (let index = 0; index < count; index++) {
    let cursor = featureOffsets[index] ?? 0;

    for (const key of own[index] ?? []) {
      const id = keyToId.get(key);
      if (id !== undefined) {
        featureIds[cursor++] = id;
      }
    }
  }

  const postingOffsets = new Int32Array(featureCount + 1);

  for (let id = 0; id < featureCount; id++) {
    postingOffsets[id + 1] = (postingOffsets[id] ?? 0) + (featureCounts[id] ?? 0);
  }

  const postingItems = new Int32Array(postingOffsets[featureCount] ?? 0);
  const writeCursor = Int32Array.from(postingOffsets);

  for (let index = 0; index < count; index++) {
    const start = featureOffsets[index] ?? 0;
    const end = featureOffsets[index + 1] ?? 0;

    for (let pos = start; pos < end; pos++) {
      const id = featureIds[pos] ?? 0;
      const dest = writeCursor[id] ?? 0;
      postingItems[dest] = index;
      writeCursor[id] = dest + 1;
    }
  }

  const featureWeights = new Float64Array(featureCount);

  for (let id = 0; id < featureCount; id++) {
    featureWeights[id] = 1 / Math.log2(1 + (featureCounts[id] ?? 0));
  }

  const sizes = Int32Array.from(bodies ?? shapes, (bytes) => bytes.length);

  return {
    count,
    sizes,
    ownSizes,
    featureOffsets,
    featureIds,
    postingOffsets,
    postingItems,
    featureWeights,
    featureCount,
  };
}

/**
 * Places each function after the functions it shares the most code with across nested DEFLATE
 * recency tiers, breaking ties by content hash and moving >32 KiB bodies to the tail.
 */
function tieredGreedyOrder(index: FeatureIndex, hashes: Uint32Array): number[] {
  const {
    count,
    sizes,
    ownSizes,
    featureOffsets,
    featureIds,
    postingOffsets,
    postingItems,
    featureWeights,
    featureCount,
  } = index;
  const denominators = new Float64Array(count);

  for (let i = 0; i < count; i++) {
    denominators[i] = ((ownSizes[i] ?? 0) + SMALL) ** SIZE_EXPONENT;
  }

  const placed = new Uint8Array(count);
  const largeTail: number[] = [];

  for (let i = 0; i < count; i++) {
    if ((sizes[i] ?? 0) > DEFLATE_WINDOW) {
      largeTail.push(i);
      placed[i] = 1;
    }
  }

  const bySizeAndHash = (a: number, b: number) =>
    (sizes[a] ?? 0) - (sizes[b] ?? 0) || (hashes[a] ?? 0) - (hashes[b] ?? 0);

  largeTail.sort(bySizeAndHash);

  const seeds: number[] = [];
  for (let i = 0; i < count; i++) {
    if (!placed[i]) {
      seeds.push(i);
    }
  }
  seeds.sort(bySizeAndHash);

  const order: number[] = [];
  const occurrences = TIERS.map(() => new Int32Array(featureCount));
  const oldest = new Int32Array(TIERS.length);
  const windowBytes = new Int32Array(TIERS.length);
  const scores = new Float64Array(count);
  const activeCount = new Int32Array(count);
  const activeList: number[] = [];
  const inActive = new Uint8Array(count);
  let seedCursor = 0;

  function updateWindow(func: number, tierOcc: Int32Array, change: 1 | -1, scale: number): void {
    const start = featureOffsets[func] ?? 0;
    const end = featureOffsets[func + 1] ?? 0;

    for (let pos = start; pos < end; pos++) {
      const feature = featureIds[pos] ?? 0;
      const previous = tierOcc[feature] ?? 0;
      const next = previous + change;
      tierOcc[feature] = next;

      if ((previous === 0) === (next === 0)) {
        continue;
      }

      const delta = change * scale * (featureWeights[feature] ?? 0);
      const pStart = postingOffsets[feature] ?? 0;
      const pEnd = postingOffsets[feature + 1] ?? 0;

      for (let p = pStart; p < pEnd; p++) {
        const other = postingItems[p] ?? 0;
        if (placed[other]) {
          continue;
        }
        scores[other] = (scores[other] ?? 0) + delta;
        activeCount[other] = (activeCount[other] ?? 0) + change;
        if (change === 1 && !inActive[other]) {
          inActive[other] = 1;
          activeList.push(other);
        }
      }
    }
  }

  const targetLength = count - largeTail.length;

  while (order.length < targetLength) {
    let best = -1;
    let bestScore = 0;
    let write = 0;

    for (let i = 0; i < activeList.length; i++) {
      const candidate = activeList[i] ?? 0;
      if (placed[candidate] || (activeCount[candidate] ?? 0) <= 0) {
        inActive[candidate] = 0;
        scores[candidate] = 0;
        continue;
      }
      activeList[write++] = candidate;
      const relative = (scores[candidate] ?? 0) / (denominators[candidate] ?? SMALL);
      if (
        relative > bestScore ||
        (relative === bestScore && best !== -1 && (hashes[candidate] ?? 0) < (hashes[best] ?? 0))
      ) {
        bestScore = relative;
        best = candidate;
      }
    }
    activeList.length = write;

    if (best === -1) {
      while (seedCursor < seeds.length) {
        const candidate = seeds[seedCursor++];
        if (candidate !== undefined && !placed[candidate]) {
          best = candidate;
          break;
        }
      }
    }

    if (best === -1) {
      throw new Error("function order is incomplete");
    }

    placed[best] = 1;
    order.push(best);
    const bodySize = sizes[best] ?? 0;

    for (let t = 0; t < TIERS.length; t++) {
      const tier = TIERS[t];
      const tierOcc = occurrences[t];
      if (!tier || !tierOcc) {
        continue;
      }
      windowBytes[t] = (windowBytes[t] ?? 0) + bodySize;
      updateWindow(best, tierOcc, 1, tier.weight);

      while ((windowBytes[t] ?? 0) > tier.bytes && (oldest[t] ?? 0) < order.length - 1) {
        const expiredIndex = oldest[t] ?? 0;
        oldest[t] = expiredIndex + 1;
        const expired = order[expiredIndex];
        if (expired === undefined) {
          throw new Error("missing function in recency window");
        }
        windowBytes[t] = (windowBytes[t] ?? 0) - (sizes[expired] ?? 0);
        updateWindow(expired, tierOcc, -1, tier.weight);
      }
    }
  }

  return [...order, ...largeTail];
}

/**
 * Merges consecutive twin functions into atomic micro-clusters and relocates stranded clusters
 * into capacity-capped 24 KiB buckets (staggered on odd rounds) using two-sided seam insertion.
 */
function relocateMicroClusters(index: FeatureIndex, initialOrder: readonly number[]): number[] {
  const { count, sizes, featureOffsets, featureIds, featureWeights, featureCount } = index;
  let order = [...initialOrder];
  const mark = new Int32Array(featureCount);
  let epoch = 0;

  const totalWeight = new Float64Array(count);
  for (let i = 0; i < count; i++) {
    let weight = 0;
    const start = featureOffsets[i] ?? 0;
    const end = featureOffsets[i + 1] ?? 0;
    for (let pos = start; pos < end; pos++) {
      weight += featureWeights[featureIds[pos] ?? 0] ?? 0;
    }
    totalWeight[i] = weight;
  }

  const clusterOverlap = (a: MicroCluster, b: MicroCluster): number => {
    epoch++;
    for (const feature of a.features) {
      mark[feature] = epoch;
    }
    let overlap = 0;
    for (const feature of b.features) {
      if (mark[feature] === epoch) {
        overlap += featureWeights[feature] ?? 0;
      }
    }
    return overlap;
  };

  for (let round = 0; round < RELOCATE_ROUNDS; round++) {
    const main: number[] = [];
    const largeTail: number[] = [];

    for (const func of order) {
      if ((sizes[func] ?? 0) > DEFLATE_WINDOW) {
        largeTail.push(func);
      } else {
        main.push(func);
      }
    }

    const clusters: MicroCluster[] = [];
    let currentFuncs: number[] = [];
    let currentBytes = 0;

    for (const func of main) {
      const size = sizes[func] ?? 0;
      let merge = false;

      if (currentFuncs.length > 0 && currentBytes + size <= MAX_GROUP_BYTES) {
        const previous = currentFuncs[currentFuncs.length - 1] ?? 0;
        epoch++;
        const prevStart = featureOffsets[previous] ?? 0;
        const prevEnd = featureOffsets[previous + 1] ?? 0;
        for (let pos = prevStart; pos < prevEnd; pos++) {
          mark[featureIds[pos] ?? 0] = epoch;
        }
        let overlap = 0;
        const curStart = featureOffsets[func] ?? 0;
        const curEnd = featureOffsets[func + 1] ?? 0;
        for (let pos = curStart; pos < curEnd; pos++) {
          const feature = featureIds[pos] ?? 0;
          if (mark[feature] === epoch) {
            overlap += featureWeights[feature] ?? 0;
          }
        }
        const denom = Math.min(totalWeight[previous] ?? 0, totalWeight[func] ?? 0);
        if (denom > 0 && overlap / denom >= TWIN_OVERLAP) {
          merge = true;
        }
      }

      if (!merge && currentFuncs.length > 0) {
        clusters.push({ functions: currentFuncs, bytes: currentBytes, features: [] });
        currentFuncs = [];
        currentBytes = 0;
      }

      currentFuncs.push(func);
      currentBytes += size;
    }

    if (currentFuncs.length > 0) {
      clusters.push({ functions: currentFuncs, bytes: currentBytes, features: [] });
    }

    for (const cluster of clusters) {
      epoch++;
      for (const func of cluster.functions) {
        const start = featureOffsets[func] ?? 0;
        const end = featureOffsets[func + 1] ?? 0;
        for (let pos = start; pos < end; pos++) {
          const feature = featureIds[pos] ?? 0;
          if (mark[feature] !== epoch) {
            mark[feature] = epoch;
            cluster.features.push(feature);
          }
        }
      }
    }

    const buckets: number[][] = [];
    const bucketSizes: number[] = [];
    let bucket: number[] = [];
    let bucketBytes = 0;
    const firstLimit = round % 2 === 1 ? BUCKET_BYTES >> 1 : BUCKET_BYTES;

    for (let ci = 0; ci < clusters.length; ci++) {
      const cluster = clusters[ci];
      if (!cluster) {
        continue;
      }
      const limit = buckets.length === 0 ? firstLimit : BUCKET_BYTES;
      if (bucketBytes > 0 && bucketBytes + cluster.bytes > limit) {
        buckets.push(bucket);
        bucketSizes.push(bucketBytes);
        bucket = [];
        bucketBytes = 0;
      }
      bucket.push(ci);
      bucketBytes += cluster.bytes;
    }

    if (bucket.length > 0) {
      buckets.push(bucket);
      bucketSizes.push(bucketBytes);
    }

    const bucketCount = buckets.length;
    if (bucketCount <= 1) {
      break;
    }

    const featureBuckets: number[][] = Array.from({ length: featureCount }, () => []);
    const lastBucket = new Int32Array(featureCount).fill(-1);

    for (let b = 0; b < bucketCount; b++) {
      for (const ci of buckets[b] ?? []) {
        for (const feature of clusters[ci]?.features ?? []) {
          if (lastBucket[feature] !== b) {
            lastBucket[feature] = b;
            featureBuckets[feature]?.push(b);
          }
        }
      }
    }

    const featureInBucketCount = new Int32Array(featureCount);
    const bucketScores = new Float64Array(bucketCount);
    const bucketMark = new Int32Array(bucketCount);
    const touched: number[] = [];
    let bucketEpoch = 0;

    type Move = { cluster: number; from: number; to: number; gain: number };
    const moves: Move[] = [];

    for (let b = 0; b < bucketCount; b++) {
      const list = buckets[b] ?? [];
      for (const ci of list) {
        for (const feature of clusters[ci]?.features ?? []) {
          featureInBucketCount[feature] = (featureInBucketCount[feature] ?? 0) + 1;
        }
      }

      for (const ci of list) {
        const cluster = clusters[ci];
        if (!cluster || cluster.bytes > MAX_MOVABLE_GROUP_BYTES) {
          continue;
        }

        bucketEpoch++;
        touched.length = 0;

        for (const feature of cluster.features) {
          const weight = featureWeights[feature] ?? 0;
          const selfOnly = featureInBucketCount[feature] === 1;
          const listForFeature = featureBuckets[feature] ?? [];

          for (let j = 0; j < listForFeature.length; j++) {
            const targetBucket = listForFeature[j] ?? 0;
            if (targetBucket === b && selfOnly) {
              continue;
            }
            if (bucketMark[targetBucket] !== bucketEpoch) {
              bucketMark[targetBucket] = bucketEpoch;
              bucketScores[targetBucket] = 0;
              touched.push(targetBucket);
            }
            bucketScores[targetBucket] = (bucketScores[targetBucket] ?? 0) + weight;
          }
        }

        const windowScore = (targetBucket: number): number => {
          const center =
            bucketMark[targetBucket] === bucketEpoch ? (bucketScores[targetBucket] ?? 0) : 0;
          const left =
            targetBucket > 0 && bucketMark[targetBucket - 1] === bucketEpoch
              ? (bucketScores[targetBucket - 1] ?? 0)
              : 0;
          const right =
            targetBucket + 1 < bucketCount && bucketMark[targetBucket + 1] === bucketEpoch
              ? (bucketScores[targetBucket + 1] ?? 0)
              : 0;
          return center + NEIGHBOR_BUCKET_WEIGHT * (left + right);
        };

        const currentScore = windowScore(b);
        let bestBucket = b;
        let bestScore = currentScore * MIN_GAIN_RATIO + 0.5;

        for (let j = 0; j < touched.length; j++) {
          const targetBucket = touched[j] ?? 0;
          if (targetBucket === b) {
            continue;
          }
          const score = windowScore(targetBucket);
          if (score > bestScore) {
            bestScore = score;
            bestBucket = targetBucket;
          }
        }

        if (bestBucket !== b) {
          moves.push({ cluster: ci, from: b, to: bestBucket, gain: bestScore - currentScore });
        }
      }

      for (const ci of list) {
        for (const feature of clusters[ci]?.features ?? []) {
          featureInBucketCount[feature] = 0;
        }
      }
    }

    if (moves.length === 0) {
      break;
    }

    moves.sort((a, b) => b.gain - a.gain || a.cluster - b.cluster);

    const destination = new Int32Array(clusters.length);
    for (let b = 0; b < bucketCount; b++) {
      for (const ci of buckets[b] ?? []) {
        destination[ci] = b;
      }
    }

    const liveBytes = Int32Array.from(bucketSizes);
    let accepted = 0;

    for (const move of moves) {
      const size = clusters[move.cluster]?.bytes ?? 0;
      if ((liveBytes[move.to] ?? 0) + size <= MAX_BUCKET_BYTES) {
        destination[move.cluster] = move.to;
        liveBytes[move.from] = (liveBytes[move.from] ?? 0) - size;
        liveBytes[move.to] = (liveBytes[move.to] ?? 0) + size;
        accepted++;
      }
    }

    if (accepted === 0) {
      break;
    }

    const stay: number[][] = Array.from({ length: bucketCount }, () => []);
    const incoming: number[][] = Array.from({ length: bucketCount }, () => []);

    for (let b = 0; b < bucketCount; b++) {
      for (const ci of buckets[b] ?? []) {
        const dest = destination[ci] ?? b;
        if (dest === b) {
          stay[b]?.push(ci);
        } else {
          incoming[dest]?.push(ci);
        }
      }
    }

    for (let b = 0; b < bucketCount; b++) {
      const dest = stay[b];
      const arrivals = incoming[b];
      if (!dest || !arrivals) {
        continue;
      }

      for (const ci of arrivals) {
        const cluster = clusters[ci];
        if (!cluster) {
          continue;
        }
        if (dest.length === 0) {
          dest.push(ci);
          continue;
        }

        epoch++;
        for (const feature of cluster.features) {
          mark[feature] = epoch;
        }

        const overlaps = new Float64Array(dest.length);
        for (let pos = 0; pos < dest.length; pos++) {
          let overlap = 0;
          const existing = clusters[dest[pos] ?? 0];
          if (existing) {
            for (const feature of existing.features) {
              if (mark[feature] === epoch) {
                overlap += featureWeights[feature] ?? 0;
              }
            }
          }
          overlaps[pos] = overlap;
        }

        let bestPos = 0;
        let bestDelta = overlaps[0] ?? 0;
        const endDelta = overlaps[dest.length - 1] ?? 0;

        if (endDelta > bestDelta) {
          bestDelta = endDelta;
          bestPos = dest.length;
        }

        for (let pos = 1; pos < dest.length; pos++) {
          const gain = (overlaps[pos - 1] ?? 0) + (overlaps[pos] ?? 0);
          if (gain <= bestDelta) {
            continue;
          }
          const left = clusters[dest[pos - 1] ?? 0];
          const right = clusters[dest[pos] ?? 0];
          if (!left || !right) {
            continue;
          }
          const delta = gain - clusterOverlap(left, right);
          if (delta > bestDelta) {
            bestDelta = delta;
            bestPos = pos;
          }
        }

        dest.splice(bestPos, 0, ci);
      }
    }

    order = [];
    for (const list of stay) {
      for (const ci of list) {
        const cluster = clusters[ci];
        if (cluster) {
          for (const func of cluster.functions) {
            order.push(func);
          }
        }
      }
    }
    for (const func of largeTail) {
      order.push(func);
    }
  }

  return order;
}

/** Orders a module's functions by shared code and call targets for compression. */
export function orderModule(
  module: WasmModule,
  forGzip = false,
): { order: number[]; output: Uint8Array } {
  const shapes = module.shapes();
  const shapeHashes = Uint32Array.from(shapes, hashBytes);
  const firstOrder = tieredGreedyOrder(buildFeatureIndex(shapes), shapeHashes);
  const firstOutput = module.write({ order: firstOrder });

  if (!forGzip) {
    return { order: firstOrder, output: firstOutput };
  }

  const canonical = new WasmModule(firstOutput);
  const { shapes: canonicalShapes, calls } = canonical.shapesAndCalls();
  const bodyHashes = Uint32Array.from(canonicalShapes, hashBytes);
  const bodyIndex = buildFeatureIndex(canonicalShapes, canonical.bodies, calls);
  const grouped = relocateMicroClusters(bodyIndex, tieredGreedyOrder(bodyIndex, bodyHashes));
  const output = canonical.write({ order: grouped, mergeSegments: true });
  const order = grouped.map((index) => {
    const original = firstOrder[index];
    if (original === undefined) {
      throw new Error("missing function in canonical order");
    }
    return original;
  });

  return { order, output };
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
  const same = (a: WasmModule, b: WasmModule) =>
    a.bodies.every((body, i) => Buffer.compare(body, b.bodies[i] ?? new Uint8Array()) === 0);

  if (same(aligned, module) || same(renamed, aligned)) {
    throw new Error("WASM alignment or local renaming did not apply");
  }

  const { order, output } = orderModule(renamed, forGzip);

  if (order.every((index, i) => index === i) || new Set(order).size !== renamed.bodies.length) {
    throw new Error("WASM function ordering did not apply");
  }

  return {
    output,
    named: () => {
      if (!names.size) {
        throw new Error("missing function names");
      }
      return renamed.withNames(output, names, order);
    },
  };
}
