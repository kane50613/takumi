import type { Node } from "@takumi-rs/helpers";
import {
  type JsonSource,
  lazy,
  needsArgs,
  Prepared,
  prepareSource,
  readSource,
  renderPrepared,
  resolveDocument,
  sheetsOf,
  toNativeSource,
  splitExtras,
  type Awaitable,
  type ListedFont,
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
  PreparedRenderOptions,
  PreparedSource,
  PrepareOptions,
  RenderOptions,
} from "./api";
import type {
  MeasuredSize as BindingMeasuredSize,
  MeasureOptions as BindingMeasureOptions,
  PageOverride,
  PdfRenderOptions,
  PageRules,
  RegisteredFamily,
  RendererOptions,
  RenderNeeds,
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

/** The document source a binding reads: HTML as written, a tree as JSON when it can, or a tree. */
type BindingSource = Node | string | JsonSource;

/**
 * A PDF binding: the wasm renderer, which works on the calling thread, or the native one, which
 * works on a thread pool and returns promises.
 *
 * @internal
 */
export type PdfBinding = WasmBinding<RegisteredFamily> & {
  render(
    source: BindingSource,
    options: PdfRenderOptions,
    signal?: AbortSignal,
  ): Awaitable<Uint8Array>;
  measure(
    source: BindingSource,
    options: BindingMeasureOptions,
    signal?: AbortSignal,
  ): Awaitable<BindingMeasuredSize>;
  needs(
    source: BindingSource,
    options: PdfRenderOptions,
    fonts?: ListedFont[],
    signal?: AbortSignal,
  ): Awaitable<RenderNeeds>;
};

/**
 * How an entry point makes the binding behind its {@link PdfRenderer}.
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

  /** Reads what a document and its bands need under `options`, then loads their font subsets and fetches their images. */
  prepare(node: NodeInput, options: PrepareOptions = {}): Promise<PreparedSource> {
    return this.read(node, options, prepareSource);
  }

  /** Renders a node tree, JSX, an HTML string, or a prepared document to PDF bytes. */
  render(
    document: PreparedSource,
    options?: PreparedRenderOptions,
  ): Promise<Uint8Array<ArrayBuffer>>;
  render(node: NodeInput, options?: RenderOptions): Promise<Uint8Array<ArrayBuffer>>;
  async render(
    node: PreparedSource | NodeInput,
    options: RenderOptions = {},
  ): Promise<Uint8Array<ArrayBuffer>> {
    const { inner, fonts } = await this.ready();

    return renderPrepared(
      fonts,
      node instanceof Prepared ? node : await this.read(node, options, readSource),
      node instanceof Prepared ? options : { signal: options.signal },
      async (native, opts, signal) => plainBytes(await inner.render(native, opts, signal)),
    );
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
      return renderPrepared(fonts, node, {}, (native, opts, signal) =>
        inner.measure(native, opts, signal),
      );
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

    return renderPrepared(fonts, prepared, {}, (native, opts, signal) =>
      inner.measure(native, opts, signal),
    );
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

/** `bytes` as a plain `Uint8Array`, not the Node `Buffer` the native binding returns. */
function plainBytes(bytes: Uint8Array): Uint8Array<ArrayBuffer> {
  return bytes.buffer instanceof ArrayBuffer
    ? new Uint8Array(bytes.buffer, bytes.byteOffset, bytes.byteLength)
    : new Uint8Array(bytes);
}

/**
 * The functions an entry point exports, each on a renderer `create` makes once.
 *
 * @internal
 */
export type SharedRenderer = {
  /** Prepares with a lazily created shared {@link PdfRenderer}. */
  prepare(node: NodeInput, options?: PrepareOptions): Promise<PreparedSource>;
  /** Renders with a lazily created shared {@link PdfRenderer}. */
  render(
    document: PreparedSource,
    options?: PreparedRenderOptions,
  ): Promise<Uint8Array<ArrayBuffer>>;
  render(node: NodeInput, options?: RenderOptions): Promise<Uint8Array<ArrayBuffer>>;
  /** Measures with a lazily created shared {@link PdfRenderer}. */
  measure(document: PreparedSource): Promise<MeasuredSize>;
  measure(node: NodeInput, options?: MeasureOptions): Promise<MeasuredSize>;
};

/**
 * {@link SharedRenderer} on the renderer `create` makes the first time one is called.
 *
 * @internal
 */
export function sharedRenderer(create: () => BackendPdfRenderer): SharedRenderer {
  const shared = lazy(create);

  return {
    prepare: (node: NodeInput, options?: PrepareOptions) => shared().prepare(node, options),
    render: (node: PreparedSource | NodeInput, options?: RenderOptions) =>
      node instanceof Prepared ? shared().render(node, options) : shared().render(node, options),
    measure: (node: PreparedSource | NodeInput, options?: MeasureOptions) =>
      node instanceof Prepared ? shared().measure(node) : shared().measure(node, options),
  };
}
