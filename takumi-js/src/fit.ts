import type { MeasuredNode, MeasuredTextRun } from "@takumi-rs/core";
import { measure, type RenderInput, type RenderOptions } from "./render";

/** Options for {@link fitFontSize}: the bounds of the size, and those {@link measure} takes. */
export type FitFontSizeOptions = RenderOptions & {
  /** The smallest font size to try, in px. */
  min: number;
  /** The largest font size to try, in px. */
  max: number;
  /** The most lines a block of text may wrap to. */
  maxLines?: number;
};

/** Whether `run` sits beside `other` and not on a line above or below, by its vertical middle. */
function sharesLine(run: MeasuredTextRun, other: MeasuredTextRun): boolean {
  const middle = run.y + run.height / 2;

  return middle > other.y && middle < other.y + other.height;
}

function countLines(runs: readonly MeasuredTextRun[]): number {
  let lines = 0;
  let tallest: MeasuredTextRun | undefined;

  for (const run of runs) {
    if (!tallest || !(sharesLine(run, tallest) || sharesLine(tallest, run))) {
      lines += 1;
      tallest = run;
    } else if (run.height > tallest.height) {
      tallest = run;
    }
  }

  return lines;
}

/** Whether the text in `node` stays within its boxes and `maxLines`. */
function textFits(node: MeasuredNode, maxLines: number): boolean {
  return (
    countLines(node.runs) <= maxLines &&
    node.runs.every((run) => run.x + run.width <= node.width + 0.5) &&
    node.children.every((child) => textFits(child, maxLines))
  );
}

/**
 * Finds the largest whole font size from `min` to `max` at which `content` fits, or `null` when
 * `min` is too large already. It fits when no word is wider than its box, no block of text wraps
 * to more than `maxLines`, and the whole is no taller than `height`.
 *
 * @example
 * ```tsx
 * import { fitFontSize } from "takumi-js";
 *
 * const title = (fontSize: number) => <h1 style={{ fontSize, margin: 0 }}>{post.title}</h1>;
 * const fontSize = await fitFontSize(title, { width: 720, min: 48, max: 108, maxLines: 2 });
 * ```
 */
export async function fitFontSize(
  content: (fontSize: number) => RenderInput,
  { min, max, maxLines = Infinity, height = Infinity, ...options }: FitFontSizeOptions,
): Promise<number | null> {
  if (!(min <= max)) {
    throw new RangeError(`\`min\` must not be larger than \`max\`, got ${min} and ${max}`);
  }

  let low = 0;
  let high = Math.floor(max - min) + 1;

  while (low < high) {
    const middle = Math.floor((low + high) / 2);
    const measured = await measure(content(min + middle), options);

    if (measured.height <= height && textFits(measured, maxLines)) {
      low = middle + 1;
    } else {
      high = middle;
    }
  }

  return low === 0 ? null : min + low - 1;
}
