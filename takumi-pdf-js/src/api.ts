import type { CssInput, Node } from "@takumi-rs/helpers";
import type {
  DocumentInput,
  FallbacksLoader,
  FontLoader,
  ImagesInput,
  JsonSource,
  Prepared,
  PrepareImagesInput,
  SourceExtras,
} from "@takumi-rs/bindings-js";
import type { PageRules } from "../pkg/takumi_pdf_wasm";

export type {
  CacheMode,
  CacheOptions,
  FontCacheOptions,
  RendererOptions,
} from "../pkg/takumi_pdf_wasm";
export type { FontLoader, ImagesInput, PrepareImagesInput } from "@takumi-rs/bindings-js";
export type {
  DefaultFallbacksOptions,
  Fallback,
  FallbackAsset,
  FallbacksLoader,
} from "@takumi-rs/bindings-js";
export { defaultFallbacks, Prepared } from "@takumi-rs/bindings-js";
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
 * percentage heights do not resolve. An `@page` rule in the document's CSS
 * wins over the page options.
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
    /** Runs before the render resolves, with what the layout found. An error or rejection rejects the render. */
    onLayout?: (layout: LayoutInfo) => void | Promise<void>;
    /** Stops the render before it reads the document or draws it. */
    signal?: AbortSignal;
  };

/** What {@link RenderOptions.onLayout} learns about a render. */
export type LayoutInfo = {
  /** The pages in the PDF, so with `pageRanges` only the ones it keeps. */
  pageCount: number;
};

/** The render options that only change how laid-out pages are written to the file. */
type OutputOnly =
  | "metadata"
  | "outline"
  | "backgroundColor"
  | "uncoveredText"
  | "onLayout"
  | "pdfa"
  | "tagged"
  | "attachments";

/** `Omit` that distributes over unions, so the page and conformance variants survive. */
type DistributiveOmit<T, K extends PropertyKey> = T extends unknown ? Omit<T, K> : never;

/** Options for {@link PdfRenderer.prepare}: everything {@link RenderOptions} lays out with. */
export type PrepareOptions = DistributiveOmit<RenderOptions, OutputOnly | "images"> & {
  /** Images to use as they are, and how to fetch the rest the document draws. */
  images?: PrepareImagesInput;
  /** Returns fonts and images for the characters no font draws, such as {@link defaultFallbacks}. */
  loadFallbacks?: FallbacksLoader;
  signal?: AbortSignal;
};

/** Options for rendering a {@link PreparedSource}: how its pages are written to the file. */
export type PreparedRenderOptions = ConformanceOptions &
  Pick<
    PagedOptions & RenderOptions,
    "metadata" | "outline" | "backgroundColor" | "uncoveredText" | "onLayout"
  > & {
    signal?: AbortSignal;
  };

/** A document {@link PdfRenderer.prepare} readied, with its fonts and images loaded. */
export type PreparedSource = Prepared<Node | string | JsonSource, DocumentLayout>;

/** Layout options with page bands resolved for the binding. */
type DocumentLayout = DistributiveOmit<
  PrepareOptions,
  keyof SourceExtras | "css" | "header" | "footer" | "pages"
> & {
  header?: Node | string;
  footer?: Node | string;
  pages?: PageRules;
  css?: CssInput[];
};
