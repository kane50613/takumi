/** An element as written: references in `attributes` and text stay undecoded. */
export type MarkupElement = {
  name: string;
  attributes: Record<string, string>;
  children: MarkupNode[];
};

export type MarkupNode = MarkupElement | MarkupText;

export type MarkupText = {
  value: string;
  /** Whether a `&` in `value` stands for itself, as in an `<iframe>`. */
  raw: boolean;
};

const voidTags = new Set([
  "area",
  "base",
  "br",
  "col",
  "embed",
  "hr",
  "img",
  "input",
  "link",
  "meta",
  "source",
  "track",
  "wbr",
]);

// https://html.spec.whatwg.org/multipage/parsing.html#parsing-html-fragments
const rawTextTags = new Set([
  "script",
  "style",
  "xmp",
  "iframe",
  "noembed",
  "noframes",
  "noscript",
]);
const textTags = new Set(["textarea", "title"]);

/** Elements of an SVG or MathML tree whose children are HTML again. */
const htmlIslands = new Set(["foreignobject", "desc"]);

const tagName = /[a-z][^\t\n\f\r />]*/iy;
const attribute =
  /[\t\n\f\r /]*([^\t\n\f\r />][^\t\n\f\r />=]*)(?:[\t\n\f\r ]*=[\t\n\f\r ]*(?:"([^"]*)"?|'([^']*)'?|([^\t\n\f\r >]*)))?/y;
const comment = /(?:-?>|[\s\S]*?--!?>)/y;
const tagEnd = /[\t\n\f\r /]*>/y;

/** Matches the sticky `pattern` in `markup` at `index`. */
function matchAt(pattern: RegExp, markup: string, index: number): RegExpExecArray | null {
  pattern.lastIndex = index;

  return pattern.exec(markup);
}

type OpenElement = { element: MarkupElement; key: string; foreign: boolean };

/** Reads `markup` as an HTML parser reads a fragment, without the end tags HTML implies. */
export function parseMarkup(markup: string): MarkupNode[] {
  return new MarkupParser(markup).parse();
}

class MarkupParser {
  private readonly roots: MarkupNode[] = [];
  private readonly open: OpenElement[] = [];
  /** How many of `open` have each name, so an end tag without a start costs no search. */
  private readonly openNames = new Map<string, number>();
  private index = 0;

  constructor(private readonly markup: string) {}

  parse(): MarkupNode[] {
    const { markup } = this;

    while (this.index < markup.length) {
      const start = markup.indexOf("<", this.index);

      if (start < 0) {
        this.text(markup.slice(this.index));
        break;
      }

      this.text(markup.slice(this.index, start));
      this.index = start;
      this.markupAt(start);
    }

    return this.roots;
  }

  /** Reads what the `<` at `start` begins, which is text when it begins nothing. */
  private markupAt(start: number): void {
    const { markup } = this;
    const next = markup.charAt(start + 1);

    if (markup.startsWith("<!--", start)) {
      // `<!-->` and `<!--->` are whole comments.
      const body = matchAt(comment, markup, start + 4);
      this.index = body ? start + 4 + body[0].length : markup.length;
    } else if (this.open.at(-1)?.foreign && markup.startsWith("<![CDATA[", start)) {
      const end = this.after("]]>", start);
      const text = markup.slice(start + 9, markup.endsWith("]]>", end) ? end - 3 : end);

      this.text(text.replaceAll("&", "&amp;").replaceAll("<", "&lt;"));
      this.index = end;
    } else if (next === "!" || next === "?") {
      this.index = this.after(">", start);
    } else if (next === "/") {
      this.endTag(start + 2);
    } else {
      this.startTag(start + 1);
    }
  }

  /** The index after the next `mark` from `from`, or the end of the markup without one. */
  private after(mark: string, from: number): number {
    const index = this.markup.indexOf(mark, from);

    return index < 0 ? this.markup.length : index + mark.length;
  }

  private children(): MarkupNode[] {
    return this.open.at(-1)?.element.children ?? this.roots;
  }

  /** Appends text, joining the text before it when only a comment stood between. */
  private text(value: string, raw = false): void {
    if (!value) {
      return;
    }

    const siblings = this.children();
    const last = siblings.at(-1);

    if (last && "value" in last && last.raw === raw) {
      last.value += value;
    } else {
      siblings.push({ value, raw });
    }
  }

  private endTag(nameStart: number): void {
    const name = matchAt(tagName, this.markup, nameStart)?.[0].toLowerCase();

    this.index = this.after(">", nameStart);

    if (!name || !this.openNames.get(name)) {
      return;
    }

    for (let closed = this.open.pop(); closed; closed = this.open.pop()) {
      this.openNames.set(closed.key, (this.openNames.get(closed.key) ?? 1) - 1);

      if (closed.key === name) {
        return;
      }
    }
  }

  private startTag(nameStart: number): void {
    const { markup } = this;
    const written = matchAt(tagName, markup, nameStart)?.[0];

    if (!written) {
      this.text("<");
      this.index = nameStart;
      return;
    }

    const key = written.toLowerCase();
    const parent = this.open.at(-1);
    const inForeign = parent !== undefined && parent.foreign && !htmlIslands.has(parent.key);
    const foreign = inForeign || key === "svg" || key === "math";
    const attributes = new Map<string, string>();

    this.index = nameStart + written.length;

    for (
      let match = matchAt(attribute, markup, this.index);
      match;
      match = matchAt(attribute, markup, this.index)
    ) {
      const [whole, raw = "", double, single, bare] = match;
      const name = foreign ? raw : raw.replace(/[A-Z]/g, (letter) => letter.toLowerCase());

      if (!attributes.has(name)) {
        attributes.set(name, double ?? single ?? bare ?? "");
      }
      this.index += whole.length;
    }

    const end = matchAt(tagEnd, markup, this.index)?.[0];

    if (end === undefined) {
      // The markup ends inside the tag, which HTML drops.
      this.index = markup.length;
      return;
    }

    this.index += end.length;

    const element: MarkupElement = {
      name: foreign ? written : key,
      attributes: Object.fromEntries(attributes),
      children: [],
    };

    this.children().push(element);

    if (end.endsWith("/>") || (!foreign && voidTags.has(key))) {
      return;
    }

    this.open.push({ element, key, foreign });
    this.openNames.set(key, (this.openNames.get(key) ?? 0) + 1);

    // A style sheet or script inside an SVG runs to its end tag too, so a `<` in it needs no escape.
    if (foreign ? key === "style" || key === "script" : rawTextTags.has(key) || textTags.has(key)) {
      this.rawText(key, !foreign && rawTextTags.has(key));
    }
  }

  /** Reads the text of the element `name` up to its end tag, which closes it. */
  private rawText(name: string, raw: boolean): void {
    const endTag = new RegExp(`</${name}(?=[\\t\\n\\f\\r />])`, "gi");

    endTag.lastIndex = this.index;

    const end = endTag.exec(this.markup)?.index ?? this.markup.length;

    this.text(this.markup.slice(this.index, end), raw);
    this.index = end;
  }
}

/** Writes `element` as markup an XML reader takes too. */
export function writeElement({ name, attributes, children }: MarkupElement): string {
  const written = Object.entries(attributes)
    .map(([key, value]) => ` ${key}="${value.replaceAll('"', "&quot;")}"`)
    .join("");

  if (children.length === 0) {
    return `<${name}${written} />`;
  }

  const content = children
    .map((child) => ("value" in child ? child.value : writeElement(child)))
    .join("");

  return `<${name}${written}>${content}</${name}>`;
}
