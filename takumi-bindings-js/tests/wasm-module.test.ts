import { describe, expect, test } from "bun:test";

import { WasmModule } from "../src/wasm-renderer";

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

  test("initSync during a pending load throws instead of replacing the instance", () => {
    const module = new WasmModule(
      () => new Promise<string>(() => {}),
      () => "sync",
    );

    void module.init();
    expect(() => module.initSync({ module: undefined })).toThrow("already loading");
  });

  test("rendering before anything loads the module asks for the binary", async () => {
    const module = new WasmModule(
      async () => "output",
      () => "sync",
    );

    await expect(module.whenLoaded()).rejects.toThrow("Pass its binary as `module`");
  });
});

describe("WasmModule.whenLoaded", () => {
  test("starts a load from a source, awaiting a function or a module namespace", async () => {
    const sources: unknown[] = [];
    const module = new WasmModule<string, string, string>(
      async (source) => {
        sources.push(
          await (typeof source === "object" && "module_or_path" in source
            ? source.module_or_path
            : source),
        );

        return "output";
      },
      () => "sync",
    );

    let read = false;

    await module.whenLoaded(async () => ({ default: "binary" }));
    await module.whenLoaded(async () => {
      read = true;

      return "other";
    });
    expect(sources).toEqual(["binary"]);
    expect(read).toBe(false);
  });
});
