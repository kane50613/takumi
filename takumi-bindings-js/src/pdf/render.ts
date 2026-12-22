import { type RenderInput, resolveDocument } from "../document";
import type { FromJsxOptions } from "../jsx";
import { isBytes, type JobEngine, type JobPlan, runJob, splitExtras } from "../job";
import { toNativeSource } from "../node-source";
import type { FontRegistry, RegisteredFamilyLike } from "../renderer";
import { sheetsOf } from "../wasm-renderer";
import type {
  BandInput,
  MeasuredSize,
  MeasureOptions,
  PageRulesInput,
  RenderOptions,
} from "./options";

const PAGE_RULES = ["first", "last", "odd", "even"] as const;
const PAGE_OVERRIDE_FIELDS = ["header", "footer"] as const;

/** What one page rule draws in place of the document's bands, each band resolved to a tree. */
type PageOverride = { header?: unknown; footer?: unknown };

/** Page rules with every document input resolved to a node tree. */
type ResolvedRules = { pages: Partial<Record<(typeof PAGE_RULES)[number], PageOverride>> };

/**
 * A binding that renders PDFs: the wasm renderer, whose steps run on the calling thread, or the
 * native one, whose steps run on a thread pool and return promises.
 *
 * @internal
 */
export type PdfEngine<TJob = unknown> = JobEngine<TJob> & {
  /** Starts a job that renders `source` to PDF bytes, or measures it, once it has every resource. */
  beginPdf(
    source: unknown,
    options: object | undefined,
    plan: JobPlan,
    output: "pdf" | "measure",
  ): TJob;
};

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

async function resolveRules(input: PageRulesInput, jsx: FromJsxOptions): Promise<ResolvedRules> {
  const resolved: ResolvedRules = { pages: {} };

  rejectNonObject(input, "pages");
  rejectUnknownKeys(input, PAGE_RULES, "page rule");
  for (const rule of PAGE_RULES) {
    const override = input[rule];

    if (override == null) {
      continue;
    }
    rejectNonObject(override, `pages.${rule}`);
    rejectUnknownKeys(override, PAGE_OVERRIDE_FIELDS, `field of pages.${rule}`);

    const page: PageOverride = {};

    for (const band of PAGE_OVERRIDE_FIELDS) {
      const value = override[band];

      if (value == null) {
        continue;
      }
      if (value === false) {
        page[band] = false;
        continue;
      }
      page[band] = await resolveDocument(value, jsx);
    }
    resolved.pages[rule] = page;
  }
  return resolved;
}

/** What the binding reads a document as: HTML as written, a tree as JSON when it can, or JSX rendered. */
async function resolveNode(input: RenderInput, jsx: FromJsxOptions): Promise<unknown> {
  return toNativeSource(await resolveDocument(input, jsx));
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
  jsx: FromJsxOptions,
) {
  const [main, headerResult, footerResult, pagesResult] = await Promise.all([
    resolveNode(node, jsx),
    header == null || header === false ? undefined : resolveDocument(header, jsx),
    footer == null || footer === false ? undefined : resolveDocument(footer, jsx),
    pages == null ? undefined : resolveRules(pages, jsx),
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
 * Renders a node tree, JSX, or an HTML string to PDF bytes on `engine`, whose fonts `fonts` loads.
 *
 * @internal
 */
export async function renderPdfOn<TFamily extends RegisteredFamilyLike, TJob>(
  engine: PdfEngine<TJob>,
  fonts: FontRegistry<TFamily>,
  node: RenderInput,
  options: RenderOptions = {},
): Promise<Uint8Array<ArrayBuffer>> {
  const {
    extras,
    layout: { header, footer, pages, css, ...rest },
  } = splitExtras(options);
  const document = await resolveLayout(
    node,
    { header, footer, pages, css },
    {
      onWarning: extras.onWarning,
    },
  );
  const output = await runJob(
    fonts,
    extras,
    engine,
    (plan, images) =>
      engine.beginPdf(document.node, { ...rest, ...document.layout, images }, plan, "pdf"),
    isBytes,
  );
  return plainBytes(output);
}

/**
 * Lays out a node tree on `engine` without rendering it, and returns its size in CSS px.
 *
 * @internal
 */
export async function measurePdfOn<TFamily extends RegisteredFamilyLike, TJob>(
  engine: PdfEngine<TJob>,
  fonts: FontRegistry<TFamily>,
  node: RenderInput,
  options: MeasureOptions = {},
): Promise<MeasuredSize> {
  const {
    extras,
    layout: { css, ...rest },
  } = splitExtras(options);
  const main = await resolveNode(node, { onWarning: extras.onWarning });
  const layout = { ...rest, css: sheetsOf(css, []) };

  return runJob(
    fonts,
    extras,
    engine,
    (plan, images) => engine.beginPdf(main, { ...layout, images }, plan, "measure"),
    isMeasuredSize,
  );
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
