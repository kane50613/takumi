import { expect, mock, test } from "bun:test";
import * as backend from "@takumi-rs/core";
import { RendererProvider } from "../src/backend/renderer";
import type { Backend } from "../src/backend/types";

function current(provider: RendererProvider) {
  return provider.use(async (renderer) => renderer);
}

test("coalesces loading and reuses one renderer per provider", async () => {
  const pending = Promise.withResolvers<Backend>();
  const load = mock(() => pending.promise);
  const provider = new RendererProvider(load);
  expect(load).not.toHaveBeenCalled();
  const first = current(provider);
  const second = current(provider);
  expect(load).toHaveBeenCalledTimes(1);
  pending.resolve(backend);
  expect(await first).toBe(await second);
  expect(await current(provider)).toBe(await first);
  expect(load).toHaveBeenCalledTimes(1);
});

test("independent providers do not share renderer instances", async () => {
  const load = mock(async () => backend);
  const first = new RendererProvider(load);
  const second = new RendererProvider(load);
  expect(await current(first)).not.toBe(await current(second));
  expect(load).toHaveBeenCalledTimes(2);
});

test("failed loading retries on the next render", async () => {
  const load = mock<() => Promise<Backend>>()
    .mockRejectedValueOnce(new Error("backend unavailable"))
    .mockResolvedValue(backend);
  const provider = new RendererProvider(load);
  await expect(current(provider)).rejects.toThrow("backend unavailable");
  expect(await current(provider)).toBeInstanceOf(backend.Renderer);
  expect(load).toHaveBeenCalledTimes(2);
});

test("renderer construction can retry without reloading the backend", async () => {
  let constructions = 0;
  class RetryingRenderer extends backend.Renderer {
    constructor() {
      super();
      if (++constructions === 1) {
        throw new Error("construction failed");
      }
    }
  }
  const load = mock(async () => ({ ...backend, Renderer: RetryingRenderer }));
  const provider = new RendererProvider(load);
  await expect(current(provider)).rejects.toThrow("construction failed");
  expect(await current(provider)).toBeInstanceOf(RetryingRenderer);
  expect(load).toHaveBeenCalledTimes(1);
});

test("a retry cannot overlap constructor fonts left by a failed backend load", async () => {
  const pending = Promise.withResolvers<ArrayBuffer>();
  const started = Promise.withResolvers<void>();
  const font = mock(() => {
    started.resolve();

    return pending.promise;
  });
  const load = mock<() => Promise<Backend>>()
    .mockRejectedValueOnce(new Error("backend unavailable"))
    .mockResolvedValue(backend);
  const provider = new RendererProvider(load, [{ name: "Mono", data: font }]);
  const first = current(provider);
  const retry = first.catch(() => current(provider));

  await started.promise;
  await new Promise((resolve) => setTimeout(resolve, 0));

  const attempts = font.mock.calls.length;

  pending.resolve(await Bun.file("../assets/fonts/geist/GeistMono[wght].woff2").arrayBuffer());
  await expect(first).rejects.toThrow("backend unavailable");
  expect(await retry).toBeInstanceOf(backend.Renderer);
  expect(attempts).toBe(1);
  provider.dispose();
});

test("keeps a renderer configure replaced while renders wait for its creation", async () => {
  const freed: unknown[] = [];
  const built: unknown[] = [];
  class CountingRenderer extends backend.Renderer {
    constructor(options?: ConstructorParameters<typeof backend.Renderer>[0]) {
      super(options);
      built.push(options);
    }

    free(): void {
      freed.push(this);
    }
  }
  const pending = Promise.withResolvers<Backend>();
  const provider = new RendererProvider(() => pending.promise);
  const waiting = provider.use(async (renderer) => {
    expect(freed).not.toContain(renderer);

    return renderer;
  });

  provider.configure({ cache: { maxBytes: 1024 } });
  pending.resolve({ ...backend, Renderer: CountingRenderer });

  const renderer = await waiting;

  expect(built).toEqual([undefined]);
  expect(freed).toEqual([renderer]);
  expect(await provider.use(async (next) => next)).not.toBe(renderer);
  expect(built).toEqual([undefined, { cache: { maxBytes: 1024 } }]);
});

test("dispose releases each renderer once its last call settles", async () => {
  const free = mock(() => {});

  class CountingRenderer extends backend.Renderer {
    free(): void {
      free();
    }
  }

  const provider = new RendererProvider(async () => ({ ...backend, Renderer: CountingRenderer }));
  const first = Promise.withResolvers<void>();
  const second = Promise.withResolvers<void>();
  const last = Promise.withResolvers<void>();

  await provider.use(async () => {});

  const firstCall = provider.use(() => first.promise);
  const secondCall = provider.use(() => second.promise);

  provider.configure({});
  await provider.use(async () => {});

  const lastCall = provider.use(() => last.promise);

  provider.dispose();
  provider.dispose();
  expect(free).not.toHaveBeenCalled();
  first.resolve();
  await firstCall;
  expect(free).not.toHaveBeenCalled();
  last.resolve();
  await lastCall;
  expect(free).toHaveBeenCalledTimes(1);
  second.reject(new Error("offline"));
  await expect(secondCall).rejects.toThrow("offline");
  expect(free).toHaveBeenCalledTimes(2);
});
