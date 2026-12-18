import {
  type JobEngine,
  type JobPlan,
  isBytes,
  lazy,
  type Reported,
  resolveDocument,
  runJob,
  sheetsOf,
  splitExtras,
  toNativeSource,
  type WasmBinding,
  type WasmModule,
  WasmRenderer,
} from "@takumi-rs/bindings-js";
import type {
  BandInput,
  MeasuredSize,
  MeasureOptions,
  NodeInput,
  PageRulesInput,
  RenderOptions,
} from "./api";
import type {
  PageOverride,
  PageRules,
  RegisteredFamily,
  RendererOptions,
} from "../pkg/takumi_pdf_wasm";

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
      page[band] = await resolveDocument(value);
    }
    resolved.pages[rule] = page;
  }
  return resolved;
}

/** What the binding reads a document as: HTML as written, a tree as JSON when it can, or JSX rendered. */
async function resolveNode(input: NodeInput): Promise<unknown> {
  return toNativeSource(await resolveDocument(input));
}

/** A document's main tree as the binding reads it, and the layout options that carry its bands and the CSS they bring. */
async function resolveLayout(
  node: NodeInput,
  {
    header,
    footer,
    pages,
    css,
  }: {
    header?: BandInput;
    footer?: BandInput;
    pages?: PageRulesInput;
    css?: RenderOptions["css"];
  },
) {
  const [main, headerResult, footerResult, pagesResult] = await Promise.all([
    resolveNode(node),
    header == null || header === false ? undefined : resolveDocument(header),
    footer == null || footer === false ? undefined : resolveDocument(footer),
    pages == null ? undefined : resolveRules(pages),
  ]);

  return {
    node: main,
    layout: {
      header: headerResult,
      footer: footerResult,
      pages: pagesResult?.pages,
      css: sheetsOf(css, []),
    },
  };
}

/**
 * A PDF binding: the wasm renderer, whose steps run on the calling thread, or the native one, whose
 * steps run on a thread pool and return promises.
 *
 * @internal
 */
export type PdfBinding<TJob = unknown> = WasmBinding<RegisteredFamily> &
  JobEngine<TJob> & {
    /** Starts a job that renders `source` to PDF bytes, or measures it, once it has every resource. */
    begin(
      source: unknown,
      options: object | undefined,
      plan: JobPlan,
      output: "pdf" | "measure",
    ): TJob;
  };

/**
 * How an entry point makes the binding behind its {@link BackendPdfRenderer}.
 *
 * @internal
 */
export type PdfBackend = {
  module: Pick<WasmModule<unknown, unknown, unknown>, "isLoaded" | "whenLoaded">;
  create(options?: RendererOptions): PdfBinding;
};

/**
 * A PDF renderer holding registered fonts, on the binding an entry point gives it.
 *
 * @internal
 */
export class BackendPdfRenderer extends WasmRenderer<RegisteredFamily, PdfBinding> {
  protected constructor(backend: PdfBackend, options?: RendererOptions) {
    super(backend.module, () => backend.create(options));
  }

  /** Renders a node tree, JSX, or an HTML string to PDF bytes. */
  render(
    node: NodeInput,
    options: RenderOptions & { report: true },
  ): Promise<Reported<Uint8Array<ArrayBuffer>>>;
  render(node: NodeInput, options?: RenderOptions): Promise<Uint8Array<ArrayBuffer>>;
  async render(
    node: NodeInput,
    options: RenderOptions = {},
  ): Promise<Uint8Array<ArrayBuffer> | Reported<Uint8Array<ArrayBuffer>>> {
    const { inner, fonts } = await this.ready();
    const {
      extras,
      layout: { header, footer, pages, css, ...rest },
    } = splitExtras(options);
    const document = await resolveLayout(node, { header, footer, pages, css });
    const reported = await runJob(
      fonts,
      extras,
      inner,
      (plan, images) =>
        inner.begin(document.node, { ...rest, ...document.layout, images }, plan, "pdf"),
      isBytes,
    );
    const output = plainBytes(reported.output);

    return options.report ? { ...reported, output } : output;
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
  async measure(node: NodeInput, options: MeasureOptions = {}): Promise<MeasuredSize> {
    const { inner, fonts } = await this.ready();
    const {
      extras,
      layout: { css, ...rest },
    } = splitExtras(options);
    const main = await resolveNode(node);
    const layout = { ...rest, css: sheetsOf(css, []) };
    const measured = await runJob(
      fonts,
      extras,
      inner,
      (plan, images) => inner.begin(main, { ...layout, images }, plan, "measure"),
      isMeasuredSize,
    );

    return measured.output;
  }
}

/** Whether `output` is a measured size. */
function isMeasuredSize(output: unknown): output is MeasuredSize {
  return typeof output === "object" && output !== null && "width" in output && "height" in output;
}

/** `bytes` as a plain `Uint8Array`, not the Node `Buffer` the native binding returns. */
function plainBytes(bytes: Uint8Array): Uint8Array<ArrayBuffer> {
  return bytes.buffer instanceof ArrayBuffer
    ? new Uint8Array(bytes.buffer, bytes.byteOffset, bytes.byteLength)
    : new Uint8Array(bytes);
}

/**
 * The functions an entry point exports, each on a renderer `create` makes on first use.
 *
 * @internal
 */
export type SharedRenderer = {
  /** Renders with a lazily created shared renderer. */
  render(
    node: NodeInput,
    options: RenderOptions & { report: true },
  ): Promise<Reported<Uint8Array<ArrayBuffer>>>;
  render(node: NodeInput, options?: RenderOptions): Promise<Uint8Array<ArrayBuffer>>;
  /** Measures with a lazily created shared renderer. */
  measure(node: NodeInput, options?: MeasureOptions): Promise<MeasuredSize>;
};

/**
 * The functions an entry point exports on a renderer `create` makes on first use.
 *
 * @internal
 */
export function sharedRenderer(create: () => BackendPdfRenderer): SharedRenderer {
  const shared = lazy(create);

  function render(
    node: NodeInput,
    options: RenderOptions & { report: true },
  ): Promise<Reported<Uint8Array<ArrayBuffer>>>;
  function render(node: NodeInput, options?: RenderOptions): Promise<Uint8Array<ArrayBuffer>>;
  function render(
    node: NodeInput,
    options?: RenderOptions,
  ): Promise<Uint8Array<ArrayBuffer> | Reported<Uint8Array<ArrayBuffer>>> {
    return options?.report
      ? shared().render(node, { ...options, report: true })
      : shared().render(node, options);
  }

  return {
    render,
    measure: (node: NodeInput, options?: MeasureOptions) => shared().measure(node, options),
  };
}
