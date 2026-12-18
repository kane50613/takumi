import {
  type Cache,
  type JobEngine,
  type JobPlan,
  isBytes,
  lazy,
  type RenderInput,
  type Reported,
  resolveDocument,
  runJob,
  sheetsOf,
  splitExtras,
  toNativeSource,
  type WasmBinding,
  type WasmModule,
  WasmRenderer,
  type WasmSource,
} from "@takumi-rs/bindings-js";
import type {
  BandInput,
  MeasuredSize,
  MeasureOptions,
  PageRulesInput,
  RenderOptions,
  RendererOptions,
} from "./api";
import type { WasmRendererChoice } from "./wasm";
import type {
  PageOverride,
  PageRules,
  RegisteredFamily,
  RendererOptions as BindingRendererOptions,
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
async function resolveNode(input: RenderInput): Promise<unknown> {
  return toNativeSource(await resolveDocument(input));
}

/** A document's main tree as the binding reads it, and the layout options that carry its bands and the CSS they bring. */
async function resolveLayout(
  node: RenderInput,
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
  create(options?: BindingRendererOptions): PdfBinding;
  /** The binary to load when neither the renderer nor an earlier load names one. */
  source?: () => Promise<WasmSource<unknown>>;
};

/**
 * A PDF renderer holding registered fonts, on the binding an entry point gives it.
 *
 * @internal
 */
export class BackendPdfRenderer extends WasmRenderer<RegisteredFamily, PdfBinding> {
  private readonly source: WasmSource<unknown> | undefined;

  constructor(backend: PdfBackend, options: RendererOptions & WasmRendererChoice = {}) {
    const { fonts, module, cache, ...binding } = options;

    super(
      backend.module,
      (cacheOptions) => backend.create({ ...binding, cache: cacheOptions }),
      fonts,
      cache,
    );
    this.source = module ?? backend.source;
  }

  /** Renders a node tree, JSX, or an HTML string to PDF bytes. */
  render(
    node: RenderInput,
    options: RenderOptions & WasmRendererChoice & { report: true },
  ): Promise<Reported<Uint8Array<ArrayBuffer>>>;
  render(
    node: RenderInput,
    options?: RenderOptions & WasmRendererChoice,
  ): Promise<Uint8Array<ArrayBuffer>>;
  async render(
    node: RenderInput,
    { module, ...options }: RenderOptions & WasmRendererChoice = {},
  ): Promise<Uint8Array<ArrayBuffer> | Reported<Uint8Array<ArrayBuffer>>> {
    const { inner, fonts } = await this.ready(module ?? this.source);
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
  async measure(
    node: RenderInput,
    { module, ...options }: MeasureOptions & WasmRendererChoice = {},
  ): Promise<MeasuredSize> {
    const { inner, fonts } = await this.ready(module ?? this.source);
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

/** The functions a renderer has, and a wasm entry's top-level functions with `TChoice` as their `module`. */
export type RendererFunctions<TChoice extends WasmRendererChoice = Record<never, never>> = {
  /** Renders a node tree, JSX, or an HTML string to PDF bytes. */
  render(
    node: RenderInput,
    options: RenderOptions & TChoice & { report: true },
  ): Promise<Reported<Uint8Array<ArrayBuffer>>>;
  render(node: RenderInput, options?: RenderOptions & TChoice): Promise<Uint8Array<ArrayBuffer>>;
  /** Lays out a node tree without rendering and returns its size in CSS px. */
  measure(node: RenderInput, options?: MeasureOptions & TChoice): Promise<MeasuredSize>;
};

/**
 * The functions of the renderer `create` makes on first use.
 *
 * @internal
 */
export function renderFunctions<TChoice extends WasmRendererChoice = Record<never, never>>(
  create: () => BackendPdfRenderer,
): RendererFunctions<TChoice> {
  const renderer = lazy(create);

  function render(
    node: RenderInput,
    options: RenderOptions & TChoice & { report: true },
  ): Promise<Reported<Uint8Array<ArrayBuffer>>>;
  function render(
    node: RenderInput,
    options?: RenderOptions & TChoice,
  ): Promise<Uint8Array<ArrayBuffer>>;
  function render(
    node: RenderInput,
    options?: RenderOptions & WasmRendererChoice,
  ): Promise<Uint8Array<ArrayBuffer> | Reported<Uint8Array<ArrayBuffer>>> {
    return options?.report
      ? renderer().render(node, { ...options, report: true })
      : renderer().render(node, options);
  }

  return {
    render,
    measure: (node, options) => renderer().measure(node, options),
  };
}

/** A renderer that owns its fonts, cache, and memory, apart from the one the top-level functions share. */
export type Renderer = RendererFunctions & {
  /** The renderer's cache. */
  readonly cache: Cache;
  /** Releases the renderer's fonts and memory. A render after this rejects. */
  dispose(): void;
  [Symbol.dispose](): void;
};

/**
 * A renderer of its own on `backend`.
 *
 * @internal
 */
export function rendererOn(
  backend: PdfBackend,
  options?: RendererOptions & WasmRendererChoice,
): Renderer {
  const renderer = new BackendPdfRenderer(backend, options);
  const dispose = () => renderer.free();

  return {
    ...renderFunctions(() => renderer),
    cache: renderer.cache,
    dispose,
    [Symbol.dispose]: dispose,
  };
}
