import { describe, expect, test } from "bun:test";

import { loadWasm, WasmModule, WasmRenderer } from "../src/wasm-renderer";

describe("WasmModule", () => {
  test("a load that fails lets the next init try again", async () => {
    let attempts = 0;
    const module = new WasmModule(
      async () => {
        attempts += 1;

        if (attempts === 1) {
          throw new Error("offline");
        }

        return "output";
      },
      () => "sync",
    );

    await expect(module.init()).rejects.toThrow("offline");
    expect(await module.init()).toBe("output");
    expect(module.isLoaded()).toBe(true);
  });

  test("initSync after a failed load keeps its result for the next init", async () => {
    let asyncLoads = 0;
    const module = new WasmModule(
      async () => {
        asyncLoads += 1;
        throw new Error("offline");
      },
      () => "sync",
    );

    await expect(module.init()).rejects.toThrow("offline");
    expect(module.initSync({ module: undefined })).toBe("sync");
    expect(await module.init()).toBe("sync");
    expect(asyncLoads).toBe(1);
  });

  test("a source that nothing reads may reject", async () => {
    const rejected: unknown[] = [];
    const listen = (reason: unknown) => rejected.push(reason);
    process.on("unhandledRejection", listen);
    const module = new WasmModule<string, undefined, string>(
      async () => "async",
      () => "sync",
    );
    module.initSync({ module: undefined });

    expect(await module.init(Promise.reject(new Error("bare")))).toBe("sync");
    expect(await module.init({ module_or_path: Promise.reject(new Error("held")) })).toBe("sync");
    await new Promise((resolve) => setTimeout(resolve, 0));
    process.off("unhandledRejection", listen);

    expect(rejected).toEqual([]);
  });

  test("initSync during a pending load throws instead of replacing the instance", () => {
    const module = new WasmModule(
      () => new Promise<string>(() => {}),
      () => "sync",
    );

    void module.init();
    expect(() => module.initSync({ module: undefined })).toThrow("already loading");
  });

  test("rendering before anything loads the module asks for init", async () => {
    const module = new WasmModule(
      async () => "output",
      () => "sync",
    );

    await expect(module.whenLoaded()).rejects.toThrow("Call init()");
  });

  test("compiles bytes itself, whichever way they are handed over", async () => {
    const bytes = new Uint8Array([0, 0x61, 0x73, 0x6d, 1, 0, 0, 0]);
    const loadBytes = async (source?: BufferSource | { module_or_path: Promise<BufferSource> }) => {
      const module = new WasmModule<BufferSource, BufferSource, string>(
        () => Promise.reject(new Error("read by the generated loader")),
        (source) =>
          "module" in source && source.module instanceof WebAssembly.Module ? "ok" : "raw",
        () => Promise.resolve(bytes),
      );

      return module.init(source);
    };

    expect(await loadBytes(bytes)).toBe("ok");
    expect(await loadBytes(bytes.buffer)).toBe("ok");
    expect(await loadBytes({ module_or_path: Promise.resolve(bytes) })).toBe("ok");
    expect(await loadBytes()).toBe("ok");
  });
});

test("a rejected font list rejects the call while the module is loading", async () => {
  const loading = Promise.withResolvers<void>();
  class Renderer extends WasmRenderer<never, never> {
    start(fonts: Promise<never>) {
      return this.ready({ fonts });
    }
  }
  const renderer = new Renderer(
    { isLoaded: () => false, whenLoaded: () => loading.promise },
    () => {
      throw new Error("module finished first");
    },
  );
  const result = renderer.start(Promise.reject(new Error("fonts failed")));
  setImmediate(() => loading.resolve());
  await expect(result).rejects.toThrow("fonts failed");
});

test("an abort stops a call that waits for the module or its fonts", async () => {
  class Renderer extends WasmRenderer<never, never> {
    start(signal: AbortSignal, fonts?: Promise<never>) {
      return this.ready({ fonts, signal });
    }
  }
  const create = () => {
    throw new Error("made a renderer");
  };
  const never = new Promise<never>(() => {});
  const loading = new Renderer({ isLoaded: () => false, whenLoaded: () => never }, create);
  const loaded = new Renderer(
    { isLoaded: () => false, whenLoaded: () => Promise.resolve() },
    create,
  );
  const controller = new AbortController();
  const calls = [loading.start(controller.signal), loaded.start(controller.signal, never)];

  controller.abort(new Error("cancelled"));

  for (const call of calls) {
    await expect(call).rejects.toThrow("cancelled");
  }
  await expect(
    loading.start(controller.signal, Promise.reject(new Error("fonts failed"))),
  ).rejects.toThrow("cancelled");
});

test("loadWasm leaves a source that is not bytes or a module to the generated loader", async () => {
  const response = new Response();
  const read = (source?: Response | { module_or_path: Promise<Response> }) =>
    loadWasm(
      source,
      async (held) => held?.module_or_path,
      () => {
        throw new Error("compiled here");
      },
    );

  expect(await read(response)).toBe(response);
  expect(await read({ module_or_path: Promise.resolve(response) })).toBe(response);
  expect(await read()).toBeUndefined();
});
