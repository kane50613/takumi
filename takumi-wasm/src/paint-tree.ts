import type {
  ElementInfo,
  Glyph,
  IgnoredDeclaration,
  DecodedImage,
  Matrix,
  RawDrawable,
  RawEffects,
  RawFont,
  RawPaintTree,
  RawPaintNode,
  RawTextRun,
  Rect,
  Shape,
} from "../pkg/takumi_wasm";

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
  readonly image: DecodedImage;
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

type RawNode<Type extends RawPaintNode["type"]> = Extract<RawPaintNode, { type: Type }>;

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

export class PaintTreeView implements PaintTree {
  readonly width: number;
  readonly height: number;
  readonly fonts: readonly Font[];
  readonly root: BoxNode;
  readonly nodes: readonly PaintNode[];
  readonly ignoredDeclarations: readonly IgnoredDeclaration[];
  readonly #raw: RawPaintTree;
  readonly #files: ReleasableFiles;
  readonly #listing: Listing;
  #steps: readonly PaintStep[] | undefined;

  /** Wraps the serialized tree `raw`, reading font files and run outlines from `painted`. */
  constructor(raw: RawPaintTree, painted: PaintedFiles) {
    const files = new ReleasableFiles(painted);

    this.#raw = raw;
    this.#files = files;
    this.width = raw.width;
    this.height = raw.height;
    this.ignoredDeclarations = raw.ignoredDeclarations ?? [];
    this.fonts = raw.fonts.map((font, index) => ({
      ...font,
      data: lazy(() => files.fontData(index) ?? new Uint8Array()),
    }));
    this.#listing = new Listing(raw.nodes, this.fonts, files);

    const root = this.#listing.at(0);

    if (root.type !== "box") throw new Error("The tree's root is not a box");
    this.root = root;
    this.nodes = inDocumentOrder(root);
  }

  get steps(): readonly PaintStep[] {
    this.#steps ??= this.#raw.steps.flatMap((step): PaintStep[] => {
      const node = this.#listing.at(step.node);

      if (step.type === "draw") {
        return [
          {
            type: "draw",
            node,
            drawables:
              step.part === "outline" && node.type === "box" ? node.outline : node.drawables,
          },
        ];
      }
      if (node.type !== "box") return [];
      if (step.type === "begin-group") {
        return node.effects ? [{ type: step.type, node, effects: node.effects }] : [];
      }
      if (step.type === "begin-clip") {
        return node.overflowClip ? [{ type: step.type, node, clip: node.overflowClip }] : [];
      }
      return [{ type: step.type, node }];
    });
    return this.#steps;
  }

  toJSON(): SerializedPaintTree {
    return {
      version: SERIALIZED_VERSION,
      tree: this.#raw,
      outlines: this.#raw.nodes.map((node) =>
        node.type === "text"
          ? node.runs.map((_, index) => this.#files.runOutlines(node.id, index) ?? [])
          : null,
      ),
    };
  }

  free(): void {
    this.#files.free();
  }

  [Symbol.dispose](): void {
    this.free();
  }
}

/** A tree's files until `free()` releases them, after which reading them throws. */
class ReleasableFiles implements PaintedFiles {
  #files: PaintedFiles | undefined;

  constructor(files: PaintedFiles) {
    this.#files = files;
  }

  free(): void {
    this.#files?.free();
    this.#files = undefined;
  }

  fontData(index: number): Uint8Array | undefined {
    return this.#live().fontData(index);
  }

  runOutlines(node: number, run: number): readonly (string | null)[] | undefined {
    return this.#live().runOutlines(node, run);
  }

  #live(): PaintedFiles {
    if (!this.#files) {
      throw new Error("The paint tree was freed");
    }

    return this.#files;
  }
}

/** `root` and its descendants in document order. */
function inDocumentOrder(root: BoxNode): PaintNode[] {
  const ordered: PaintNode[] = [];
  const pending: PaintNode[] = [root];

  for (let node = pending.pop(); node; node = pending.pop()) {
    ordered.push(node);
    if (node.type !== "box") continue;

    const { children } = node;

    for (let index = children.length - 1; index >= 0; index--) {
      const child = children[index];

      if (child) pending.push(child);
    }
  }
  return ordered;
}

/** The nodes as the serialized tree lists them, which is how nodes and steps name each other. */
class Listing {
  readonly fonts: readonly Font[];
  readonly files: PaintedFiles;
  readonly #nodes: readonly PaintNode[];

  constructor(raw: readonly RawPaintNode[], fonts: readonly Font[], files: PaintedFiles) {
    this.fonts = fonts;
    this.files = files;
    this.#nodes = raw.map((node) => {
      switch (node.type) {
        case "box":
          return new BoxView(node, this);
        case "text":
          return new TextView(node, this);
        case "image":
          return new ImageView(node, this);
      }
    });
  }

  /** The node listed at `index`. */
  at(index: number): PaintNode {
    const node = this.#nodes[index];

    if (!node) throw new Error(`The tree lists no node ${index}`);
    return node;
  }
}

/** A node read from its raw form, its links resolved through the listing. */
abstract class NodeView<Raw extends RawPaintNode> {
  protected readonly raw: Raw;
  protected readonly listing: Listing;
  #drawables: readonly Drawable[] | undefined;

  constructor(raw: Raw, listing: Listing) {
    this.raw = raw;
    this.listing = listing;
  }

  get element(): ElementInfo | undefined {
    return this.raw.element;
  }

  get transform(): Matrix {
    return this.raw.transform;
  }

  get width(): number {
    return this.raw.width;
  }

  get height(): number {
    return this.raw.height;
  }

  get bounds(): Rect {
    return this.raw.bounds;
  }

  get parent(): BoxNode | undefined {
    const parent = this.raw.parent === undefined ? undefined : this.listing.at(this.raw.parent);

    return parent?.type === "box" ? parent : undefined;
  }

  get drawables(): readonly Drawable[] {
    this.#drawables ??= this.raw.drawables.map((drawable) => this.resolve(drawable));
    return this.#drawables;
  }

  /** `drawable` with its glyph runs, inside groups too, named by the runs themselves. */
  protected resolve(drawable: RawDrawable): Drawable {
    switch (drawable.type) {
      case "glyphs":
        return this.resolveRun(drawable);
      case "masked":
        return {
          ...drawable,
          mask: drawable.mask.map((inner) => this.resolve(inner)),
          content: drawable.content.map((inner) => this.resolve(inner)),
        };
      case "group":
        return {
          ...drawable,
          drawables: drawable.drawables.map((inner) => this.resolve(inner)),
        };
      default:
        return drawable;
    }
  }

  /** A glyphs drawable with its run named by the run itself. */
  protected resolveRun(_drawable: Extract<RawDrawable, { type: "glyphs" }>): Drawable {
    throw new Error("Only a text node draws glyphs");
  }
}

class BoxView extends NodeView<RawNode<"box">> implements BoxNode {
  readonly type = "box";
  #outline: readonly Drawable[] | undefined;
  #effects: Effects | undefined;
  #children: readonly PaintNode[] | undefined;

  get contentBox(): Rect {
    return this.raw.contentBox;
  }

  get outline(): readonly Drawable[] {
    this.#outline ??= this.raw.outline.map((drawable) => this.resolve(drawable));
    return this.#outline;
  }

  get effects(): Effects | undefined {
    const { effects } = this.raw;

    if (!effects) return undefined;
    this.#effects ??= {
      ...effects,
      mask: effects.mask?.map((drawable) => this.resolve(drawable)),
    };
    return this.#effects;
  }

  get overflowClip(): Shape | undefined {
    return this.raw.overflowClip;
  }

  get children(): readonly PaintNode[] {
    this.#children ??= this.raw.children.map((child) => this.listing.at(child));
    return this.#children;
  }
}

class TextView extends NodeView<RawNode<"text">> implements TextNode {
  readonly type = "text";
  #runs: readonly TextRun[] | undefined;

  get textAlign(): TextNode["textAlign"] {
    return this.raw.textAlign;
  }

  get runs(): readonly TextRun[] {
    this.#runs ??= this.raw.runs.map((run, index) => this.wrap(run, index));
    return this.#runs;
  }

  protected override resolveRun(drawable: Extract<RawDrawable, { type: "glyphs" }>): Drawable {
    const run = this.runs[drawable.run];

    if (!run) throw new Error(`The text node has no run ${drawable.run}`);
    return { ...drawable, run };
  }

  private wrap(raw: RawTextRun, index: number): TextRun {
    const { font, ...fields } = raw;
    const resolved = this.listing.fonts[font];

    if (!resolved) throw new Error(`The tree lists no font ${font}`);
    return {
      ...fields,
      font: resolved,
      outlines: () => this.listing.files.runOutlines(this.raw.id, index) ?? [],
    };
  }
}

class ImageView extends NodeView<RawNode<"image">> implements ImageNode {
  readonly type = "image";

  get image(): DecodedImage {
    return this.raw.image;
  }
}

/** A function returning the one value `create` makes on the first call. */
function lazy<T>(create: () => T): () => T {
  let value: T | undefined;

  return () => (value ??= create());
}
