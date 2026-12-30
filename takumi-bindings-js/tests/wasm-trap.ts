import { expect, test } from "bun:test";
import type { Node } from "@takumi-rs/helpers";

type Renderer = {
  render(source: Node | string, options?: { fonts: Promise<never> }): Promise<unknown>;
  registerFont(bytes: Uint8Array): Promise<unknown>;
  cacheStats(): unknown;
  free(): void;
};

export function testWasmTrap(create: () => Renderer, trap: Error, initSync: () => unknown): void {
  test("only an exception escaping Wasm invalidates all its renderers", async () => {
    const renderer = create();
    const other = create();
    await expect(renderer.registerFont(new Uint8Array([1, 2]))).rejects.toThrow("Unsupported font");
    await other.render("<p>ok</p>");

    // Skip the JSON fast path. The getter throws while Rust reads the nested node.
    const source: Node & { toJSON(): never } = {
      type: "container",
      children: [
        {
          type: "container",
          get style(): never {
            throw trap;
          },
        },
      ],
      toJSON() {
        throw new Error("read as an object");
      },
    };
    await expect(renderer.render(source)).rejects.toBe(trap);
    const failed =
      /WebAssembly instance failed.*reload the module.*when the platform starts a new isolate/;
    await expect(renderer.render("<p>ok</p>")).rejects.toThrow(failed);
    await expect(
      other.render("<p>ok</p>", { fonts: new Promise<never>(() => {}) }),
    ).rejects.toThrow(failed);
    expect(() => other.cacheStats()).toThrow(failed);
    expect(create).toThrow(failed);
    expect(initSync).toThrow(failed);
    renderer.free();
    other.free();
  });
}
