import { describe, expect, test } from "bun:test";
import { TakumiError, type TakumiErrorCode } from "../../src/error";
import type { BindingRenderer } from "./cache";

/** A binding's `Renderer` with the calls whose errors these tests check. */
type CodedRenderer = new () => InstanceType<BindingRenderer> & {
  clearCache(kind?: string): void;
};

/** What `run` throws or rejects with, as the code of the `TakumiError` it must be. */
async function codeOf(run: () => unknown): Promise<TakumiErrorCode | "not a TakumiError"> {
  try {
    await run();
  } catch (error) {
    return error instanceof TakumiError ? error.code : "not a TakumiError";
  }

  throw new Error("expected the call to throw");
}

/** Runs the error-code suite against a binding's `Renderer`. */
export function testErrorCodes(Renderer: CodedRenderer): void {
  describe("error codes", () => {
    test("a canvas of no size rejects as invalid input", async () => {
      const renderer = new Renderer();

      expect(await codeOf(() => renderer.render("<div></div>", { width: 0, height: 0 }))).toBe(
        "invalid-input",
      );
    });

    test("an unknown cache kind throws as invalid input", async () => {
      const renderer = new Renderer();

      expect(await codeOf(() => renderer.clearCache("everything"))).toBe("invalid-input");
    });

    test("font bytes that do not decode reject as a font error", async () => {
      const renderer = new Renderer();

      expect(
        await codeOf(() =>
          renderer.registerFont({ name: "Broken", data: new Uint8Array([1, 2, 3, 4]) }),
        ),
      ).toBe("font");
    });

    test("an abort rejects with the platform's AbortError", async () => {
      const renderer = new Renderer();
      const controller = new AbortController();

      controller.abort();

      const render = renderer.render("<div></div>", {
        width: 4,
        height: 4,
        signal: controller.signal,
      });

      await expect(render).rejects.toMatchObject({ name: "AbortError" });
      await render.catch((error: unknown) => expect(error instanceof TakumiError).toBe(false));
    });
  });
}
