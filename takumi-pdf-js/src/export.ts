import {
  type CssInput,
  type Node,
  type DocumentInput,
  type FallbacksLoader,
  type FontLoader,
  type ImagesInput,
  type JsonSource,
  lazy,
  needsArgs,
  Prepared,
  type PrepareImagesInput,
  prepareSource,
  readSource,
  renderPrepared,
  resolveDocument,
  sheetsOf,
  toNativeSource,
  splitExtras,
  type SourceExtras,
  WasmModule,
  WasmRenderer,
  type StrictOption,
  type Reported,
} from "@takumi-rs/bindings-js";
import initWasm, {
  type InitInput,
  type InitOutput,
  initSync as initWasmSync,
  type PageOverride,
  type PageRules,
  PdfRenderer as PdfRendererInternal,
  type RegisteredFamily,
  type RendererOptions,
  type SyncInitInput,
} from "../pkg/takumi_pdf_wasm";

const wasm = new WasmModule(initWasm, initWasmSync);

/** Loads the wasm module for `takumi-pdf/no-init`. The other entries load it automatically. */
export default function init(
  source?: { module_or_path: InitInput | Promise<InitInput> } | InitInput | Promise<InitInput>,
): Promise<InitOutput> {
  return wasm.init(source);
}

/** Loads the wasm module from its bytes or a compiled `WebAssembly.Module`. */
export function initSync(source: { module: SyncInitInput } | SyncInitInput): InitOutput {
  return wasm.initSync(source);
}
export type { CacheMode, CacheOptions, RendererOptions } from "../pkg/takumi_pdf_wasm";
export type { FontLoader, ImagesInput, PrepareImagesInput } from "@takumi-rs/bindings-js";
export type {
  DefaultFallbacksOptions,
  Fallback,
  FallbackAsset,
  FallbacksLoader,
} from "@takumi-rs/bindings-js";
export { defaultFallbacks, Prepared } from "@takumi-rs/bindings-js";
export * from "@takumi-rs/bindings-js/tools";
export { PageNumber, TargetPageNumber, TotalPages } from "./primitives";
export type { CounterProps, CounterStyle } from "./primitives";

/** A document input: a takumi node tree, JSX, or an HTML string. */
export type NodeInput = DocumentInput;

/** A band on a page: a document input, or `false` for none. */
export type BandInput = NodeInput | false;

/** What some pages draw instead of the document's own bands. A field left out falls through. */
export type PageOverrideInput = {
  header?: BandInput;
  footer?: BandInput;
};

/** Overrides keyed by the pages they cover. `first` and `last` win over `odd` and `even`. */
export type PageRulesInput = {
  first?: PageOverrideInput;
  last?: PageOverrideInput;
  odd?: PageOverrideInput;
  even?: PageOverrideInput;
};

/** Explicit dimensions in CSS px (96 dpi). */
export type Dimensions = { width: number; height: number };

/** A single-page viewport. Omitting `height` sizes the page to the content. */
export type ViewportInput = { width: number; height?: number };

/** A page keyword CSS Paged Media defines, matched case-insensitively. Portrait. */
export type PageSizeName =
  | "a3"
  | "a4"
  | "a5"
  | "b4"
  | "b5"
  | "jis-b4"
  | "jis-b5"
  | "ledger"
  | "legal"
  | "letter";

/** A page size: a preset name or explicit {@link Dimensions}. */
export type PageSize = PageSizeName | Dimensions;

/**
 * One side of a page margin: a length in CSS px, or `"auto"` to fit the band
 * that draws on that side. `"auto"` never goes below the 37.8 a page starts with, and the
 * left and right sides hold no band, so they land on it.
 */
export type PageMarginSide = number | "auto";

/** A page margin: one value for all sides, or per-side values (a side left out is `auto`). */
export type PageMargin =
  | PageMarginSide
  | {
      top?: PageMarginSide;
      right?: PageMarginSide;
      bottom?: PageMarginSide;
      left?: PageMarginSide;
    };

/**
 * A page to keep: a 1-based page number, or an inclusive span. An unset `from`
 * starts at the first page; an unset `to` runs to the last.
 */
export type PageRange = number | { from?: number; to?: number };

/** What a character no registered font covers turns into on the page. */
export type UncoveredText = "error" | "placeholder" | "blank";

/**
 * Paged output (the default): content flows across pages of `size`, like
 * Puppeteer's `page.pdf()`. The layout canvas has unbounded height, so
 * percentage heights do not resolve. CSS `@page` rules in `css` are
 * not supported — page geometry comes from these options.
 */
type PagedOptions = {
  viewport?: never;
  /** Page size. Defaults to A4. */
  size?: PageSize;
  /** Swaps the page's width and height, including explicit sizes. */
  landscape?: boolean;
  /** Page margin. Defaults to `"auto"` on every side. */
  margin?: PageMargin;
  /**
   * Band repeated at the top of every page. Nodes with the `pageNumber` or
   * `totalPages` class receive the counter as text, like Chromium's print
   * templates; add a CSS `@counter-style` name (e.g. `cjk-decimal`,
   * `lower-roman`) to the class list to format it.
   */
  header?: BandInput;
  /** Band repeated at the bottom of every page; same class hooks as `header`. */
  footer?: BandInput;
  /** What some pages draw differently from the rest. */
  pages?: PageRulesInput;
  /**
   * The pages the output keeps, e.g. `[1, { from: 4, to: 8 }]`, like a print
   * dialog's page ranges. Layout and page counters still run over the whole
   * document, so a kept page shows the numbers it would in full output.
   * Ranges that keep no page reject the render.
   */
  pageRanges?: PageRange[];
};

/**
 * Single-page output: a fixed viewport, like an image render. Percentage
 * heights resolve against it and overflowing content is clipped. Omitting
 * `height` instead sizes the single page to the laid-out content, like a
 * thermal receipt; percentage heights do not resolve there.
 */
type ViewportOptions = {
  viewport: ViewportInput;
  size?: never;
  landscape?: never;
  margin?: never;
  header?: never;
  footer?: never;
  pages?: never;
  pageRanges?: never;
};

/**
 * Options for {@link PdfRenderer.measure}: page geometry (or a viewport) plus
 * layout resources. Margins do not affect the result.
 */
export type MeasureOptions = (
  | { size?: PageSize; landscape?: boolean; viewport?: never }
  | { viewport: ViewportInput; size?: never; landscape?: never }
) & {
  /** Fonts to register before layout, deduped across calls. */
  fonts?: FontLoader[];
  /** Pre-fetched images for `src` URLs in the tree. */
  images?: ImagesInput;
  /** CSS to apply before layout, one string or a list cascading in order. */
  css?: CssInput | readonly CssInput[];
  /** Per-render font stack: ordered family names used as the fallback chain. */
  fontFamilies?: string[];
  /** Default BCP-47 language tag applied to the root. */
  lang?: string;
};

/** A node tree's laid-out size in CSS px. */
export type MeasuredSize = { width: number; height: number };

/** Document metadata written to the PDF's info dictionary. */
export type PdfMetadata = {
  /** The document title. */
  title?: string;
  /** The document description (the info dictionary's subject). */
  description?: string;
  /** The document authors. */
  authors?: string[];
  /** The document keywords. */
  keywords?: string[];
  /** The tool that created the source document. */
  creator?: string;
  /**
   * UTC creation date, `YYYY-MM-DD` or `YYYY-MM-DDTHH:MM:SS`. PDF/A output
   * requires one when `metadata` is set, or `lang` on tagged output. Supplying
   * it keeps output deterministic.
   */
  creationDate?: string;
  /**
   * Custom XMP schemas written into the packet, for metadata the renderer
   * knows nothing about, e.g. the `fx:` properties a Factur-X invoice needs.
   */
  xmp?: XmpSchema[];
};

/**
 * A namespace written into the XMP packet, with the schema description PDF/A
 * requires for it.
 */
export type XmpSchema = {
  /** Human-readable name, e.g. "Factur-X PDF/A Extension". */
  name: string;
  /** Namespace prefix the properties are written under, e.g. "fx". */
  prefix: string;
  /** Namespace URI. */
  namespace: string;
  /**
   * Properties written under the namespace. Each is written as a value and
   * described in the schema, so the two cannot drift apart.
   */
  properties: XmpProperty[];
};

/** A property of an {@link XmpSchema}. */
export type XmpProperty = {
  /** Property name, e.g. "DocumentFileName". */
  name: string;
  /** Property value. */
  value: string;
  /** What the property means. PDF/A requires one. */
  description: string;
};

/** A file attached to the PDF, shown in the viewer's attachment panel. */
export type Attachment = {
  /** File name in the PDF, e.g. "factur-x.xml". */
  name: string;
  /** The file's bytes, or a string encoded as UTF-8. */
  data: Uint8Array | string;
  /** IANA media type, e.g. "application/xml". The PDF/A-3 levels require one. */
  mimeType?: string;
  /** Human-readable description. The PDF/A-3 levels require one. */
  description?: string;
  /**
   * How the file relates to the document (the PDF/A-3 AFRelationship).
   * Defaults to "unspecified".
   */
  relationship?: "source" | "data" | "alternative" | "supplement" | "unspecified";
  /**
   * UTC modification date, `YYYY-MM-DD` or `YYYY-MM-DDTHH:MM:SS`; falls back
   * to `metadata.creationDate`. The PDF/A-3 levels require one.
   */
  modificationDate?: string;
};

/** An attachment under the PDF/A-3 levels, which require the descriptive fields. */
export type ArchivalAttachment = Attachment & {
  mimeType: string;
  description: string;
};

/**
 * Standards conformance. Invalid combinations are type errors: the `a` levels
 * imply a structure tree so `tagged: false` is rejected, PDF/UA-1 is PDF
 * 1.7-only and PDF/UA-2 is PDF 2.0-only so each pairs with its own PDF/A
 * levels, and only the PDF/A-3 levels, PDF/A-4f (or plain PDF) accept
 * attachments.
 */
type ConformanceOptions =
  | {
      pdfa?: never;
      /** Structure tree: off, on (default), or validated against PDF/UA. */
      tagged?: boolean | "ua1" | "ua2";
      /** Files attached to the document. */
      attachments?: Attachment[];
    }
  | {
      /** PDF/A conformance level. Validation failures reject the render. */
      pdfa: "2b" | "2u";
      tagged?: boolean | "ua1";
      attachments?: never;
    }
  | { pdfa: "2a"; tagged?: true | "ua1"; attachments?: never }
  | { pdfa: "3b" | "3u"; tagged?: boolean | "ua1"; attachments?: ArchivalAttachment[] }
  | { pdfa: "3a"; tagged?: true | "ua1"; attachments?: ArchivalAttachment[] }
  | { pdfa: "4"; tagged?: boolean | "ua2"; attachments?: never }
  | { pdfa: "4f"; tagged?: boolean | "ua2"; attachments?: ArchivalAttachment[] };

export type RenderOptions = (PagedOptions | ViewportOptions) &
  ConformanceOptions & {
    /** Fonts to register before rendering, deduped across calls. */
    fonts?: FontLoader[];
    /**
     * Pre-fetched images for `src` URLs in the tree, e.g.
     * `[{ src: "https://…/logo.png", data: bytes }]`.
     */
    images?: ImagesInput;
    /** CSS to apply before layout, one string or a list cascading in order. */
    css?: CssInput | readonly CssInput[];
    /** Per-render font stack: ordered family names used as the fallback chain. */
    fontFamilies?: string[];
    /** Resolves to `{ output, warnings }` instead of the PDF bytes alone. */
    report?: boolean;
    /** Default BCP-47 language tag applied to the root. */
    lang?: string;
    /** Document metadata; `lang` doubles as the metadata language. */
    metadata?: PdfMetadata;
    /** Generates a PDF outline (bookmarks) from `h1`–`h6` headings. */
    outline?: boolean;
    /**
     * The paper color as a CSS color, painted under everything on every page.
     * Unset leaves the page empty, so a viewer shows its own white.
     */
    backgroundColor?: string;
    /**
     * What a character no registered font covers turns into: `"error"` (default)
     * fails the render naming it, `"placeholder"` draws the font's glyph 0, and
     * `"blank"` draws nothing. Neither of the last two reflows the line.
     *
     * `"placeholder"` is rejected with any `pdfa` level or `tagged: "ua1"` /
     * `"ua2"`, which forbid glyph 0.
     */
    uncoveredText?: UncoveredText;
    /** Stops the render before it reads the document or draws it. */
    signal?: AbortSignal;
  };

/** The render options that only change how laid-out pages are written to the file. */
type OutputOnly =
  | "metadata"
  | "outline"
  | "backgroundColor"
  | "uncoveredText"
  | "pdfa"
  | "tagged"
  | "attachments";

/** `Omit` that distributes over unions, so the page and conformance variants survive. */
type DistributiveOmit<T, K extends PropertyKey> = T extends unknown ? Omit<T, K> : never;

/** Options for {@link PdfRenderer.prepare}: everything {@link RenderOptions} lays out with. */
export type PrepareOptions = DistributiveOmit<RenderOptions, OutputOnly | "images"> & {
  /** Images to use as they are, and how to fetch the rest the document draws. */
  images?: PrepareImagesInput;
  /** Returns fonts and images for the graphemes no font of the document draws. */
  loadFallbacks?: FallbacksLoader;
  signal?: AbortSignal;
};

/** Options for rendering a {@link PreparedSource}: how its pages are written to the file. */
export type PreparedRenderOptions = ConformanceOptions &
  Pick<
    PagedOptions & RenderOptions,
    "metadata" | "outline" | "backgroundColor" | "uncoveredText"
  > & {
    signal?: AbortSignal;
    /** Rejects the render with a `TakumiError` when it gives a warning: any for `true`, or those whose code it lists. */
    strict?: StrictOption;
    /** Resolves to `{ output, warnings }` instead of the PDF bytes alone. */
    report?: boolean;
  };

/** A document {@link PdfRenderer.prepare} readied, with its fonts and images loaded. */
export type PreparedSource = Prepared<Node | string | JsonSource, DocumentLayout>;

/** The binding options a document lays out with, its bands resolved to what the wasm side reads. */
type DocumentLayout = DistributiveOmit<
  PrepareOptions,
  keyof SourceExtras | "css" | "header" | "footer" | "pages"
> & {
  header?: Node | string;
  footer?: Node | string;
  pages?: PageRules;
  css?: CssInput[];
};

const PAGE_RULES = ["first", "last", "odd", "even"] as const;
const PAGE_OVERRIDE_FIELDS = ["header", "footer"] as const;

/** Page rules with every document input resolved to a node tree. */
type ResolvedRules = { pages: PageRules; css: string[] };

function rejectNonObject(value: unknown, what: string): void {
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    throw new TypeError(`${what} takes an object`);
  }
}

function rejectUnknownKeys(object: object, known: readonly string[], what: string): void {
  const unknown = Object.keys(object).filter((key) => !known.includes(key));

  if (unknown.length > 0) {
    throw new TypeError(`unknown ${what}: ${unknown.join(", ")}`);
  }
}

async function resolveRules(input: PageRulesInput): Promise<ResolvedRules> {
  const resolved: ResolvedRules = { pages: {}, css: [] };

  rejectNonObject(input, "pages");
  rejectUnknownKeys(input, PAGE_RULES, "page rule");
  for (const rule of PAGE_RULES) {
    const override = input[rule];

    if (override == null) continue;
    rejectNonObject(override, `pages.${rule}`);
    rejectUnknownKeys(override, PAGE_OVERRIDE_FIELDS, `field of pages.${rule}`);

    const page: PageOverride = {};

    for (const band of PAGE_OVERRIDE_FIELDS) {
      const value = override[band];

      if (value == null) continue;
      if (value === false) {
        page[band] = false;
        continue;
      }
      const { node, css } = await resolveDocument(value);

      page[band] = node;
      resolved.css.push(...css);
    }
    resolved.pages[rule] = page;
  }
  return resolved;
}

/** What the wasm side reads a document as: HTML as written, a tree as JSON when it can, or JSX rendered. */
async function resolveNode(
  input: NodeInput,
): Promise<{ node: Node | string | JsonSource; css: string[] }> {
  const { node, css } = await resolveDocument(input);

  return { node: toNativeSource(node), css };
}

/** A document's main tree as the wasm side reads it, and the layout options that carry its bands and the CSS they bring. */
async function resolveLayout(
  node: NodeInput,
  {
    header,
    footer,
    pages,
    css,
  }: Pick<RenderOptions & PagedOptions, "header" | "footer" | "pages" | "css">,
) {
  const [main, headerResult, footerResult, pagesResult] = await Promise.all([
    resolveNode(node),
    header == null || header === false ? undefined : resolveDocument(header),
    footer == null || footer === false ? undefined : resolveDocument(footer),
    pages == null ? undefined : resolveRules(pages),
  ]);

  return {
    node: main.node,
    layout: {
      header: headerResult?.node,
      footer: footerResult?.node,
      pages: pagesResult?.pages,
      css: sheetsOf(css, [
        ...main.css,
        ...(headerResult?.css ?? []),
        ...(footerResult?.css ?? []),
        ...(pagesResult?.css ?? []),
      ]),
    },
  };
}

/** A PDF renderer holding registered fonts. Reuse one instance across renders. */
export class PdfRenderer extends WasmRenderer<RegisteredFamily, PdfRendererInternal> {
  constructor(options?: RendererOptions) {
    super(wasm, () => new PdfRendererInternal(options));
  }

  /** Reads what a document and its bands need under `options`, then loads their font subsets and fetches their images. */
  prepare(node: NodeInput, options: PrepareOptions = {}): Promise<PreparedSource> {
    return this.read(node, options, prepareSource);
  }

  /** Renders a node tree, JSX, an HTML string, or a prepared document to PDF bytes. */
  render(
    document: PreparedSource,
    options: PreparedRenderOptions & { report: true },
  ): Promise<Reported<Uint8Array<ArrayBuffer>>>;
  render(
    node: NodeInput,
    options: RenderOptions & { report: true },
  ): Promise<Reported<Uint8Array<ArrayBuffer>>>;
  render(
    document: PreparedSource,
    options?: PreparedRenderOptions,
  ): Promise<Uint8Array<ArrayBuffer>>;
  render(node: NodeInput, options?: RenderOptions): Promise<Uint8Array<ArrayBuffer>>;
  async render(
    node: PreparedSource | NodeInput,
    options: RenderOptions = {},
  ): Promise<Uint8Array<ArrayBuffer> | Reported<Uint8Array<ArrayBuffer>>> {
    const { inner, fonts } = await this.ready();
    const reported = await renderPrepared(
      fonts,
      node instanceof Prepared ? node : await this.read(node, options, readSource),
      node instanceof Prepared ? options : { signal: options.signal },
      (native, opts) => inner.render(native, opts),
    );

    return options.report ? reported : reported.output;
  }

  /**
   * Lays out a node tree without rendering and returns its size in CSS px.
   *
   * With page options the tree lays out against the full page width with
   * unbounded height, exactly how {@link render} measures a header or footer
   * band (`pageNumber` / `totalPages` hooks are filled with three-digit
   * counters), so the height tells you how much margin a band needs.
   *
   * The returned size is the tree's own, not the space it was laid out
   * against: a box with `width: 100px` measures 100 wide on any page.
   */
  measure(document: PreparedSource): Promise<MeasuredSize>;
  measure(node: NodeInput, options?: MeasureOptions): Promise<MeasuredSize>;
  async measure(
    node: PreparedSource | NodeInput,
    options: MeasureOptions = {},
  ): Promise<MeasuredSize> {
    const { inner, fonts } = await this.ready();

    if (node instanceof Prepared) {
      return (await renderPrepared(fonts, node, {}, (native, opts) => inner.measure(native, opts)))
        .output;
    }

    const {
      extras,
      layout: { css, ...rest },
    } = splitExtras(options);
    const main = await resolveNode(node);
    const layout = { ...rest, css: sheetsOf(css, main.css) };

    // The tree measured may itself be a band, so its counters are always in play.
    const prepared = await readSource(fonts, main.node, layout, extras, (request) =>
      inner.needs(main.node, ...needsArgs(layout, request)),
    );

    return (
      await renderPrepared(fonts, prepared, {}, (native, opts) => inner.measure(native, opts))
    ).output;
  }

  /** A document and its bands read under `options` with `collect`, which fetches their images when it prepares them. */
  private async read(
    node: NodeInput,
    options: PrepareOptions | RenderOptions,
    collect: typeof prepareSource,
  ): Promise<PreparedSource> {
    const { inner, fonts } = await this.ready();
    const {
      extras,
      layout: { header, footer, pages, css, ...rest },
    } = splitExtras(options);
    const document = await resolveLayout(node, { header, footer, pages, css });
    const layout = { ...rest, ...document.layout };

    return collect(fonts, document.node, layout, extras, (request) =>
      inner.needs(document.node, ...needsArgs(layout, request)),
    );
  }
}

const shared = lazy(() => new PdfRenderer());

/** Prepares with a lazily created shared {@link PdfRenderer}. */
export function prepare(node: NodeInput, options?: PrepareOptions): Promise<PreparedSource> {
  return shared().prepare(node, options);
}

/** Renders with a lazily created shared {@link PdfRenderer}. */
export function render(
  document: PreparedSource,
  options: PreparedRenderOptions & { report: true },
): Promise<Reported<Uint8Array<ArrayBuffer>>>;
export function render(
  node: NodeInput,
  options: RenderOptions & { report: true },
): Promise<Reported<Uint8Array<ArrayBuffer>>>;
export function render(
  document: PreparedSource,
  options?: PreparedRenderOptions,
): Promise<Uint8Array<ArrayBuffer>>;
export function render(node: NodeInput, options?: RenderOptions): Promise<Uint8Array<ArrayBuffer>>;
export function render(
  node: PreparedSource | NodeInput,
  options?: RenderOptions,
): Promise<Uint8Array<ArrayBuffer> | Reported<Uint8Array<ArrayBuffer>>> {
  const renderer = shared();

  if (options?.report) {
    const reporting = { ...options, report: true as const };

    return node instanceof Prepared
      ? renderer.render(node, reporting)
      : renderer.render(node, reporting);
  }

  return node instanceof Prepared ? renderer.render(node, options) : renderer.render(node, options);
}

/** Measures with a lazily created shared {@link PdfRenderer}. */
export function measure(document: PreparedSource): Promise<MeasuredSize>;
export function measure(node: NodeInput, options?: MeasureOptions): Promise<MeasuredSize>;
export function measure(
  node: PreparedSource | NodeInput,
  options?: MeasureOptions,
): Promise<MeasuredSize> {
  return node instanceof Prepared ? shared().measure(node) : shared().measure(node, options);
}
