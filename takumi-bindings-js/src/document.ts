import { type CssInput, isNode, type Node, type ReactElementLike } from "@takumi-rs/helpers";
import type { FromJsxOptions, fromJsx } from "@takumi-rs/helpers/jsx";
import { type EscapedHtml, isEscapedHtml, resolveEscapedHtml } from "@takumi-rs/helpers/renderer";
import type { ReactNode } from "react";
import type { SourceExtras } from "./prepared";
import type { FontLoader, ImagesInput } from "./renderer";
import { type JsonSource, toNativeSource } from "./node-source";

type FromJsx = typeof fromJsx;

let loadFromJsx: Promise<FromJsx> | undefined;

function getFromJsx(): Promise<FromJsx> {
  return (loadFromJsx ??= import("@takumi-rs/helpers/jsx").then((mod) => mod.fromJsx));
}

/** The resources and JSX settings shared by PDF and paint documents. @internal */
export type DocumentOptions = Pick<
  SourceExtras,
  "fontFamilies" | "onWarning" | "signal" | "loadFallbacks" | "graphemeImages"
> & {
  /** Fonts to register before layout, deduped across calls. */
  fonts?: FontLoader[];
  /** JSX conversion options, including the prop that supplies Tailwind classes. */
  jsx?: FromJsxOptions;
  /** Pre-fetched images for the document's URLs. */
  images?: ImagesInput;
  /** Stylesheets to apply in order before layout. */
  css?: CssInput | readonly CssInput[];
  /** Default BCP-47 language tag of the document. */
  lang?: string;
};

/** The options `T` as a call takes them, where `fonts` may be a promise. @internal */
export type WithPromisedFonts<T extends DocumentOptions> = T extends unknown
  ? Omit<T, "fonts"> & Pick<SourceExtras, "fonts">
  : never;

/**
 * A document a takumi package renders: a node tree, JSX, Hono's markup, or HTML markup.
 *
 * @internal
 */
export type DocumentInput = Node | ReactNode | ReactElementLike | EscapedHtml | string;

/**
 * `input` as a node tree or HTML a binding reads, with the CSS JSX brings: JSX rendered with
 * `jsx`, Hono's markup as the HTML Hono renders, which the binding parses as it does any HTML,
 * and the rest as is.
 *
 * @internal
 */
export async function resolveDocument(
  input: DocumentInput,
  jsx?: FromJsxOptions,
): Promise<{ node: Node | string; css: string[] }> {
  if (typeof input === "string" || isNode(input)) {
    return { node: input, css: [] };
  }

  if (isEscapedHtml(input)) {
    return { node: await resolveEscapedHtml(input), css: [] };
  }

  if (ArrayBuffer.isView(input) || input instanceof ArrayBuffer) {
    throw new TypeError(
      'Expected a React element, HTML string, or node tree, got binary bytes. Decode HTML bytes as UTF-8 first (for example, Buffer.toString("utf8") or new TextDecoder().decode(bytes)).',
    );
  }

  return (await getFromJsx())(input, jsx);
}

/** A document as a binding reads it, with the stylesheets its JSX supplies. @internal */
export async function resolveNode(
  input: DocumentInput,
  jsx?: FromJsxOptions,
): Promise<{ node: Node | string | JsonSource; css: string[] }> {
  const { node, css } = await resolveDocument(input, jsx);

  return { node: toNativeSource(node), css };
}
