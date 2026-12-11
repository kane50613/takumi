import { isNode, type Node, type ReactElementLike } from "@takumi-rs/helpers";
import { type FromJsxOptions, fromJsx } from "@takumi-rs/helpers/jsx";
import { type EscapedHtml, isEscapedHtml, resolveEscapedHtml } from "./escaped-html";
import type { ReactNode } from "react";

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

  return fromJsx(input, jsx);
}
