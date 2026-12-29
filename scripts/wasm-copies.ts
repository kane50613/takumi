import type { WasmModule } from "./wasm-module";

const I32 = 0x7f;
/** The longest copy to make in WebAssembly, whose offsets take one byte. */
const LONGEST = 128;
/** The uses that pay for the bytes of a function. */
const LEAST_USES = 4;

const WIDTHS = [
  { bytes: 16, load: [0xfd, 0], store: [0xfd, 11] },
  { bytes: 8, load: [0x29], store: [0x37] },
  { bytes: 4, load: [0x28], store: [0x36] },
  { bytes: 2, load: [0x2f], store: [0x3b] },
  { bytes: 1, load: [0x2d], store: [0x3a] },
];

/** The body of a function that copies `length` bytes from its second parameter to its first. */
function copyBody(length: number): number[] {
  const loads: number[] = [];
  const stores: number[] = [];
  let offset = 0;

  for (const { bytes, load, store } of WIDTHS) {
    for (; offset + bytes <= length; offset += bytes) {
      // Every load runs before the first store, since the two ranges may overlap.
      loads.push(0x20, 0, 0x20, 1, ...load, 0, offset);
      stores.unshift(...store, 0, offset);
    }
  }

  return [0, ...loads, ...stores, 0x0b];
}

/**
 * Turns the copies of each short constant length into calls to one function. A call takes fewer
 * bytes than `memory.copy` with its length, and V8 runs it faster than a `memory.copy` this short.
 */
export function shareCopies(module: WasmModule): void {
  const uses = new Map<number, number>();

  module.replaceCopies((length) => {
    uses.set(length, (uses.get(length) ?? 0) + 1);

    return undefined;
  });

  const functions = new Map<number, number>();

  for (const [length, count] of uses) {
    if (length > 0 && length <= LONGEST && count >= LEAST_USES) {
      functions.set(length, module.addProcedure([I32, I32], copyBody(length)));
    }
  }

  module.replaceCopies((length) => functions.get(length));
}
