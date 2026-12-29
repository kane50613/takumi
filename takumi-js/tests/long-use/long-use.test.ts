import { expect, test } from "bun:test";
import { once } from "node:events";
import { setTimeout as sleep } from "node:timers/promises";
import { Worker } from "node:worker_threads";
import { render, renderAnimation } from "../../src";
import { type Backend, documentOf, mix, rendererFactory } from "./documents";

// A renderer's state follows the number of renders, not the clock, so a short run of new documents
// stands for long use. `LONG_USE_SECONDS=600 bun test tests/long-use` runs it for longer.
const seconds = Number(process.env.LONG_USE_SECONDS ?? 40);
const allowedGrowth = 64 * 1024 * 1024;

if (!(seconds > 0 && Number.isFinite(seconds))) {
  throw new Error("LONG_USE_SECONDS must be a positive number");
}

const megabytes = (bytes: number) => Math.round(bytes / 1024 / 1024);

// Before a render starts it rejects with the signal's reason, and later as the native addon does.
function isAbort(error: unknown): boolean {
  return (
    error instanceof Error && (error.name === "TimeoutError" || error.message === "AbortError")
  );
}

function memory(): number {
  Bun.gc(true);
  return process.memoryUsage().rss;
}

async function useRoughly(backend: Backend) {
  const create = await rendererFactory(backend);
  let renderer = create();

  const draw = (seed: number, signal?: AbortSignal) => {
    const { html, size } = documentOf(seed);
    return render(html, { ...size, renderer, signal });
  };

  const known: Uint8Array[] = [];
  for (let seed = 0; seed < 20; seed++) {
    known.push(await draw(seed));
  }

  const count = { renders: 0, aborted: 0, refused: 0, workers: 0, renderers: 1 };
  const wrong = new Set<number>();
  const failures: unknown[] = [];
  const start = performance.now();
  const end = start + seconds * 1000;
  const running = () => failures.length === 0 && performance.now() < end;
  let next = known.length;

  const steps = [
    async (seed: number) => {
      const signal = AbortSignal.timeout(1 + (seed % 6));
      try {
        await draw(seed, signal);
      } catch (error) {
        if (!isAbort(error)) {
          throw error;
        }
        count.aborted++;
      }
    },
    async (seed: number) => {
      const broken = `<img src="data:image/png;base64,${btoa(`broken ${seed}`)}"><p>x`;
      await render(broken, { width: 50, height: 50, renderer });
      await expect(render(broken, { width: 0, height: 50, renderer })).rejects.toThrow();
      count.refused++;
    },
    async (seed: number) => {
      await renderAnimation({
        width: 60,
        height: 40,
        fps: 5,
        format: "gif",
        scenes: [{ durationMs: 400, node: `<div>${seed}</div>` }],
        renderer,
      });
    },
  ];

  const compare = async (seed: number) => {
    if (!Buffer.from(known[seed] ?? []).equals(await draw(seed))) {
      wrong.add(seed);
    }
  };

  const user = async () => {
    while (running()) {
      const seed = next++;
      const bits = mix(seed);
      const step = steps[bits % 20];

      if (step) {
        await step(seed);
      } else if (bits % 3 === 0) {
        await compare((bits >>> 8) % known.length);
      } else {
        await draw(seed);
      }

      count.renders++;
      if (count.renders % 50 === 0) {
        await sleep(1);
      }
      if (count.renders % 4000 === 0) {
        renderer = create();
        count.renderers++;
      }
    }
  };

  const terminateWorkers = async () => {
    while (running()) {
      const worker = new Worker(new URL("./worker.ts", import.meta.url), {
        workerData: { backend, seed: 1e8 + count.workers * 1e5 },
      });
      try {
        await once(worker, "message", { signal: AbortSignal.timeout(30_000) });
        worker.on("error", (error) => failures.push(error));
        await sleep(mix(count.workers) % 900);
      } finally {
        await worker.terminate();
      }
      count.workers++;
    }
  };

  // One reading depends on what is being drawn at that moment. A leak also lifts the lowest one.
  const lowest = async (from: number, to: number) => {
    let bytes = Infinity;
    await sleep(Math.max(0, start + from * seconds * 1000 - performance.now()));
    do {
      bytes = Math.min(bytes, memory());
      await sleep(seconds * 5);
    } while (failures.length === 0 && performance.now() < start + to * seconds * 1000);
    return bytes;
  };
  const measure = async () => {
    settled = await lowest(1 / 3, 2 / 3);
    ended = await lowest(2 / 3, 1);
  };
  let settled = 0;
  let ended = 0;

  // Every task ends before the test does, so a failure cannot disturb the next one.
  const tasks = [user(), user(), user(), user(), terminateWorkers(), measure()];
  await Promise.all(tasks.map((task) => task.catch((error) => failures.push(error))));
  const growth = ended - settled;

  for (const seed of known.keys()) {
    await compare(seed);
  }

  console.log(
    `${backend}: ${JSON.stringify(count)}, at least ${megabytes(settled)} MB in the second third, ${megabytes(growth)} MB more in the last`,
  );
  return { wrong: [...wrong], failures, growth };
}

for (const backend of ["native", "wasm"] as const) {
  test(
    `long use keeps every picture and settles its memory (${backend})`,
    async () => {
      const { wrong, failures, growth } = await useRoughly(backend);

      expect(wrong).toEqual([]);
      expect(failures).toEqual([]);
      expect(growth).toBeLessThan(allowedGrowth);
    },
    (seconds + 60) * 1000,
  );
}
