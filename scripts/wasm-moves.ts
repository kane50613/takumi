import { LiveRanges, Merges } from "./wasm-live-ranges";
import type { FunctionCode, WasmModule } from "./wasm-module";

const GET = 0x20;
const SET = 0x21;
const TEE = 0x22;

/** The local of each range once those on either side of a move share one where they can. */
function shareLocals({ parameters, types }: FunctionCode, ranges: LiveRanges): number[] {
  const locals = [...ranges.locals];
  const merges = new Merges();
  const members = new Map(locals.keys().map((range) => [merges.add(), [range]]));

  const move = (group: readonly number[], to: number): boolean => {
    const fits = group.every(
      (range) =>
        types[to] === types[locals[range] ?? 0] &&
        !ranges.arguments.has(range) &&
        !(ranges.zeros.has(range) && to < parameters) &&
        !ranges.conflicts[range]?.values().some((other) => locals[other] === to),
    );

    if (fits) {
      for (const range of group) {
        locals[range] = to;
      }
    }

    return fits;
  };

  for (const [from, to] of ranges.moves) {
    const source = members.get(merges.find(from)) ?? [];
    const target = members.get(merges.find(to)) ?? [];

    if (
      source !== target &&
      (locals[from] === locals[to] ||
        move(target, locals[from] ?? 0) ||
        move(source, locals[to] ?? 0))
    ) {
      merges.merge(from, to);
      members.set(merges.find(to), [...source, ...target]);
    }
  }

  return locals;
}

/** The local to name at each use, or nothing for one that changes no value. */
function usesOf(source: FunctionCode): (number | undefined)[] {
  const ranges = new LiveRanges(source);
  const locals = shareLocals(source, ranges);
  const names: (number | undefined)[] = ranges.uses.map((range) => locals[range]);
  const uses = source.steps.flatMap(({ opcode, local }) =>
    local ? [{ opcode, offset: local.offset }] : [],
  );

  for (const [use, { opcode, offset }] of uses.entries()) {
    const before = uses[use - 1];
    const repeats =
      before && offset - before.offset === 2 && names[use - 1] === names[use] && opcode !== GET;

    if (opcode === TEE && ranges.unread.has(use)) {
      names[use] = undefined;
    } else if (repeats && before.opcode !== SET) {
      // The first of the pair reads or writes the same local the second writes.
      if (opcode === TEE) {
        names[use] = undefined;
      } else {
        names[use - 1] = undefined;
        names[use] = before.opcode === GET ? undefined : names[use];
      }
    }
  }

  return names;
}

/**
 * Takes out the moves between locals that can share one. Binaryen adds them after its own passes,
 * where it writes the code that takes the results of a call that returns a pair.
 */
export function removeMoves(module: WasmModule): void {
  for (let removed = true; removed;) {
    const names = module.functions().map(usesOf);

    module.replaceUses(names);
    removed = names.some((uses) => uses.includes(undefined));
  }
}
