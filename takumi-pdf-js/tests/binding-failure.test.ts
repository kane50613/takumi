import { expect, spyOn, test } from "bun:test";
import { binding, useNative } from "../src/binding";

test("a failed PDF fallback preserves the native loader's error for every caller", async () => {
  useNative({
    async core() {
      throw new Error("native unavailable");
    },
    async wasm() {
      throw new Error("wasm unavailable");
    },
  });
  const printed = spyOn(console, "warn").mockImplementation(() => {});
  const messages: string[] = [];
  try {
    await Promise.all([
      expect(binding.whenLoaded()).rejects.toThrow("wasm unavailable"),
      expect(
        binding.whenLoaded({ onWarning: (warning) => messages.push(warning.message) }),
      ).rejects.toThrow("wasm unavailable"),
    ]);
    expect(printed).toHaveBeenCalledWith(expect.stringContaining("native unavailable"));
    expect(messages).toEqual([expect.stringContaining("native unavailable")]);
  } finally {
    printed.mockRestore();
  }
});
