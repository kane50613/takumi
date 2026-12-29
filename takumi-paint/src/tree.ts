import { lazy } from "@takumi-rs/bindings-js";
import type {
  ElementInfo,
  Glyph,
  IgnoredDeclaration,
  ImageSource,
  Matrix,
  RawDrawable,
  RawEffects,
  RawFont,
  RawPaintTree,
  Rect,
  Shape,
} from "../pkg/takumi_paint_wasm";

/** Something to draw, in the owning node's local space. */
export type Drawable = RawDrawable<TextRun>;

/**
 * How a node composites. Render the enclosed steps into a layer, run `filters` over it, clip it
 * to `clip`, multiply it by the alpha of `mask`, then blend it with `opacity` and `blendMode`.
 */
export type Effects = RawEffects<Drawable>;

/** A font face at one set of variation coordinates. Runs shaped with the same face share one object. */
export interface Font extends RawFont {
  /** The font file, for drawing `glyphs` with a native text API. */
  data(): Uint8Array;
}

/** Text shaped with one font and size. Its fields describe the text for exporters that lay it out again. */
export interface TextRun {
  /** The final text, after `text-transform` and any inserted ellipsis. */
  readonly text: string;
  /** The inline element the run came from, such as a `<b>`; absent for the block's own text. */
  readonly element?: ElementInfo;
  /** Start of the baseline, in the text node's local space. */
  readonly x: number;
  readonly y: number;
  readonly width: number;
  /** Index of the line the run sits on, from `0`. */
  readonly line: number;
  readonly ascent: number;
  readonly descent: number;
  readonly font: Font;
  readonly fontSize: number;
  readonly lineHeight: number;
  /** Already applied to the glyph positions. */
  readonly letterSpacing: number;
  /** Glyph ids in `font`, positioned from the baseline start. */
  readonly glyphs: readonly Glyph[];
  /**
   * Each glyph's outline as SVG path data from the baseline start, by its index in `glyphs`.
   * An empty string for a glyph with no contours, such as a space. `null` for a glyph the run's
   * color does not fill: color font layers arrive as their own drawables, and bitmap glyphs such
   * as some emoji are left out. `join("")` draws the whole run.
   */
  outlines(): readonly (string | null)[];
  /** Present when `text-fit` scales the line; maps the run's space before it is placed at `x`, `y`. */
  readonly transform?: Matrix;
}

export type PaintNode = BoxNode | TextNode | ImageNode;

/** Every node is a rectangle placed on the canvas. Its local space runs from (0, 0) to (width, height). */
interface NodeBase {
  /**
   * The element the node belongs to. A text node belongs to the element whose text it lays out, and
   * an inline element that wraps shares its element among its boxes.
   */
  readonly element: ElementInfo | undefined;
  /** Maps local space onto the canvas. */
  readonly transform: Matrix;
  readonly width: number;
  readonly height: number;
  /** The node's rectangle on the canvas, after `transform`. */
  readonly bounds: Rect;
  readonly parent: BoxNode | undefined;
  readonly drawables: readonly Drawable[];
}

/**
 * A CSS box, one line's fragment of an inline element, an inline element painting as a layer of
 * its own, which holds the fragments and text it paints, or the outlines of the elements in a
 * box's inline content.
 */
export interface BoxNode extends NodeBase {
  readonly type: "box";
  /** The box inset by border and padding, in local space. */
  readonly contentBox: Rect;
  /** Drawn after the descendants. */
  readonly outline: readonly Drawable[];
  /** Present when the box composites as a group. */
  readonly effects: Effects | undefined;
  /** Clips the descendants, from `overflow`. */
  readonly overflowClip: Shape | undefined;
  /** Boxes, text, and images the element contains, in document order, which `steps` need not paint them in. */
  readonly children: readonly PaintNode[];
}

/**
 * The laid-out text of one paragraph, or the part of it an inline element painting as a layer of
 * its own paints. Its local space is the border box of the block its lines fill.
 */
export interface TextNode extends NodeBase {
  readonly type: "text";
  /** `start` and `end` resolved against the direction. */
  readonly textAlign: "left" | "right" | "center" | "justify";
  /** In visual order. */
  readonly runs: readonly TextRun[];
}

/** A replaced image. Its local space is the content box. */
export interface ImageNode extends NodeBase {
  readonly type: "image";
  readonly image: ImageSource;
}

/** One step of painting the tree, bottom to top. */
export type PaintStep =
  | DrawStep
  | BeginGroupStep
  | { readonly type: "end-group"; readonly node: BoxNode }
  | BeginClipStep
  | { readonly type: "end-clip"; readonly node: BoxNode };

/** Draw these in order, under `node.transform`. */
interface DrawStep {
  readonly type: "draw";
  readonly node: PaintNode;
  readonly drawables: readonly Drawable[];
}

/** Start a layer for `node`; composite it per `effects` at the matching `end-group`. */
interface BeginGroupStep {
  readonly type: "begin-group";
  readonly node: BoxNode;
  readonly effects: Effects;
}

/** Clip the enclosed steps to `clip`, in `node`'s local space. */
interface BeginClipStep {
  readonly type: "begin-clip";
  readonly node: BoxNode;
  readonly clip: Shape;
}

/** A painted tree. Lengths are device pixels. */
export interface PaintTree {
  readonly width: number;
  readonly height: number;
  /** Every font the runs use. */
  readonly fonts: readonly Font[];
  /** The box every other node descends from. */
  readonly root: BoxNode;
  /**
   * Every node in document order: a box before its descendants, and a paragraph's text node
   * before the inline-blocks and images inside it.
   */
  readonly nodes: readonly PaintNode[];
  /** The steps a renderer takes, in paint order. */
  readonly steps: readonly PaintStep[];
  /** The declarations and at-rules the style parser dropped, each once. */
  readonly ignoredDeclarations: readonly IgnoredDeclaration[];
  /**
   * The tree as plain JSON, for `JSON.stringify` or a hand-off between processes. Font files are
   * left out.
   */
  toJSON(): SerializedPaintTree;
  /**
   * Releases the font files and glyph outlines the tree holds in wasm memory, which garbage
   * collection otherwise releases at no set time. Calling it again does nothing. Afterwards
   * `toJSON()`, `TextRun.outlines()`, and a `Font.data()` not read before throw.
   */
  free(): void;
  /** Frees the tree at the end of a `using` block. */
  [Symbol.dispose](): void;
}

/** The version of {@link SerializedPaintTree} this package writes and reads. */
const SERIALIZED_VERSION = 1;

/** A paint tree as plain JSON, from {@link PaintTree.toJSON}. */
export type SerializedPaintTree = {
  readonly version: typeof SERIALIZED_VERSION;
  /** The tree as the wasm module serializes it, nodes and runs named by index. */
  readonly tree: RawPaintTree;
  /**
   * Each glyph's outline, by node, run, and glyph index: `null` for a node without runs, and for
   * a glyph its run's color does not fill.
   */
  readonly outlines: readonly (readonly (readonly (string | null)[])[] | null)[];
};

/** What the wasm module keeps of a painted tree: its font files and run outlines. */
interface PaintedFiles {
  free(): void;
  fontData(index: number): Uint8Array | undefined;
  runOutlines(node: number, run: number): readonly (string | null)[] | undefined;
}

/** What `list` holds at `index`, as nodes, runs, and fonts name each other. */
function at<T>(list: readonly T[], index: number): T {
  const item = list[index];

  if (item === undefined) {
    throw new Error(`The tree lists nothing at ${index}`);
  }

  return item;
}

/** `drawables` with each glyph run, inside groups too, named by the run itself. */
function withRuns(drawables: readonly RawDrawable[], runs: readonly TextRun[]): Drawable[] {
  return drawables.map((drawable) => {
    switch (drawable.type) {
      case "glyphs":
        return { ...drawable, run: at(runs, drawable.run) };
      case "masked":
        return {
          ...drawable,
          mask: withRuns(drawable.mask, runs),
          content: withRuns(drawable.content, runs),
        };
      case "group":
        return { ...drawable, drawables: withRuns(drawable.drawables, runs) };
      default:
        return drawable;
    }
  });
}

/** `root` and its descendants in document order. */
function inDocumentOrder(root: PaintNode): PaintNode[] {
  const ordered: PaintNode[] = [];
  const pending = [root];

  for (let node = pending.pop(); node; node = pending.pop()) {
    ordered.push(node);

    if (node.type === "box") {
      for (const child of node.children.toReversed()) {
        pending.push(child);
      }
    }
  }

  return ordered;
}

/** The steps of `raw`, with the nodes it names by index and what each step draws or applies. */
function linkSteps(raw: RawPaintTree, nodes: readonly PaintNode[]): PaintStep[] {
  return raw.steps.flatMap((step): PaintStep[] => {
    const node = at(nodes, step.node);

    if (step.type === "draw") {
      const outlined = step.part === "outline" && node.type === "box";

      return [{ type: step.type, node, drawables: outlined ? node.outline : node.drawables }];
    }
    if (node.type !== "box") {
      return [];
    }
    if (step.type === "begin-group") {
      return node.effects ? [{ type: step.type, node, effects: node.effects }] : [];
    }
    if (step.type === "begin-clip") {
      return node.overflowClip ? [{ type: step.type, node, clip: node.overflowClip }] : [];
    }

    return [{ type: step.type, node }];
  });
}

/**
 * Links the nodes, runs, and fonts of the serialized tree `raw` to each other. Font files and run
 * outlines come from `painted`, until `free()` releases it.
 */
export function linkTree(raw: RawPaintTree, painted: PaintedFiles): PaintTree {
  let held: PaintedFiles | undefined = painted;
  const files = () => {
    if (!held) {
      throw new Error("The paint tree was freed");
    }

    return held;
  };
  const free = () => {
    held?.free();
    held = undefined;
  };
  const outlinesOf = (node: number, run: number) => files().runOutlines(node, run) ?? [];
  const fonts = raw.fonts.map((font, index) => ({
    ...font,
    data: lazy(() => files().fontData(index) ?? new Uint8Array()),
  }));
  const listing = { fonts, files: {} };
  const childrenOf = raw.nodes.map((): PaintNode[] => []);
  const nodes = raw.nodes.map((node, index): PaintNode & { parent: BoxNode | undefined } => {
    const { element, transform, width, height, bounds } = node;
    const runs =
      node.type === "text"
        ? node.runs.map((run, index) => ({
            ...run,
            font: at(fonts, run.font),
            outlines: () => outlinesOf(node.id, index),
          }))
        : [];
    const base = {
      element,
      transform,
      width,
      height,
      bounds,
      parent: undefined,
      drawables: withRuns(node.drawables, runs),
      // `parent` makes a cycle, so a node writes its serialized form, which names nodes by index.
      toJSON: () => ({ raw: node, listing, type: node.type }),
    };

    switch (node.type) {
      case "text":
        return { ...base, type: node.type, textAlign: node.textAlign, runs };
      case "image":
        return { ...base, type: node.type, image: node.image };
      case "box": {
        const { type, contentBox, outline, effects, overflowClip } = node;
        const mask = effects?.mask && withRuns(effects.mask, runs);

        return {
          ...base,
          type,
          contentBox,
          outline: withRuns(outline, runs),
          effects: effects && { ...effects, mask },
          overflowClip,
          children: at(childrenOf, index),
        };
      }
    }
  });

  for (const { id, children } of raw.nodes) {
    const parent = at(nodes, id);

    if (parent.type === "box") {
      for (const index of children) {
        const child = at(nodes, index);

        child.parent = parent;
        at(childrenOf, id).push(child);
      }
    }
  }

  const root = at(nodes, 0);

  if (root.type !== "box") {
    throw new Error("The tree's root is not a box");
  }

  const steps = lazy(() => linkSteps(raw, nodes));

  return {
    width: raw.width,
    height: raw.height,
    fonts,
    root,
    nodes: inDocumentOrder(root),
    get steps() {
      return steps();
    },
    ignoredDeclarations: raw.ignoredDeclarations ?? [],
    toJSON: () => ({
      version: SERIALIZED_VERSION,
      tree: raw,
      outlines: raw.nodes.map((node) =>
        node.type === "text" ? node.runs.map((_, index) => outlinesOf(node.id, index)) : null,
      ),
    }),
    free,
    [Symbol.dispose]: free,
  };
}
