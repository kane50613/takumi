import { expect, test } from "bun:test";
import { setTimeout as sleep } from "node:timers/promises";
import { Worker } from "node:worker_threads";
import { render, renderAnimation } from "../../src";
import { type Backend, documentOf, mix, rendererClass } from "./documents";

// A renderer's state follows the number of renders, not the clock, so a short run of new documents
// stands for long use. `LONG_USE_SECONDS=600 bun test tests/long-use` runs it for longer.
const seconds = Number(process.env.LONG_USE_SECONDS ?? 20);
const cacheBytes = 8 * 1024 * 1024;
const allowedGrowth = 64 * 1024 * 1024;

const megabytes = (bytes: number) => Math.round(bytes / 1024 / 1024);

function memory(): number {
  Bun.gc(true);
  return process.memoryUsage().rss;
}

async function useRoughly(backend: Backend) {
  const Renderer = await rendererClass(backend);
  const create = () => new Renderer({ cache: { maxBytes: cacheBytes } });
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
  const start = performance.now();
  const elapsed = () => (performance.now() - start) / 1000;
  let next = known.length;

  const steps = [
    async (seed: number) => {
      const signal = AbortSignal.timeout(1 + (seed % 6));
      try {
        await draw(seed, signal);
      } catch (error) {
        if (!signal.aborted) {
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

  const user = async () => {
    while (elapsed() < seconds) {
      const seed = next++;
      const bits = mix(seed);
      const step = steps[bits % 20];

      if (step) {
        await step(seed);
      } else if (bits % 3 === 0) {
        const again = (bits >>> 8) % known.length;
        if (!Buffer.from(known[again] ?? []).equals(await draw(again))) {
          wrong.add(again);
        }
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

  const failures: unknown[] = [];
  const terminateWorkers = async () => {
    while (elapsed() < seconds) {
      const worker = new Worker(new URL("./worker.ts", import.meta.url), {
        workerData: { backend, seed: 1e8 + count.workers * 1e5 },
      });
      worker.on("error", (error) => failures.push(error));
      await sleep(400 + (mix(count.workers) % 900));
      await worker.terminate();
      count.workers++;
    }
  };

  let settled = 0;
  const settle = async () => {
    await sleep(seconds * 500);
    settled = memory();
  };

  await Promise.all([user(), user(), user(), user(), terminateWorkers(), settle()]);
  const growth = memory() - settled;

  console.log(
    `${backend}: ${JSON.stringify(count)}, ${megabytes(settled)} MB halfway, ${megabytes(growth)} MB more at the end`,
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
