import { type FromJsxOptions, fromJsx, type JsxChild } from "./jsx";
import { isValidElement } from "./jsx/utils";
import type { CssInput, Element, Fragment, ReactElementLike } from "./types";
import { type EscapedHtml, isEscapedHtml, resolveEscapedHtml } from "./escaped-html";
import type { ReactNode } from "react";

/**
 * The content a render takes: JSX, Hono's markup, an HTML string, an element, a fragment
 * (`{ children }`), or the tree `fromJsx` returns. A list is JSX, so a list of elements needs a
 * parent element.
 */
export type RenderInput =
  | Element
  | Fragment
  | JsxChild[]
  | ReactNode
  | ReactElementLike
  | EscapedHtml;

/**
 * A document as a binding reads it: HTML markup, or an element tree, which only the binding can
 * check, so its type stays `unknown`.
 *
 * @internal
 */
export type DocumentSource = unknown;

/**
 * `input` as a binding reads it, told apart by the mark each kind of input carries, in order:
 * a string is HTML, Hono's escaped markup is the HTML Hono renders, a React or Preact element,
 * a list, an iterable, or a promise is JSX rendered with `jsx`, and anything else is an element
 * tree, which the binding checks against the element schema.
 *
 * @internal
 */
export async function resolveDocument(
  input: RenderInput,
  jsx?: FromJsxOptions,
): Promise<DocumentSource> {
  if (typeof input === "string") {
    return input;
  }

  if (isEscapedHtml(input)) {
    return resolveEscapedHtml(input);
  }

  if (
    isValidElement(input) ||
    input instanceof Promise ||
    (typeof input === "object" && input !== null && Symbol.iterator in input)
  ) {
    return fromJsx(input, jsx);
  }

  return input;
}

/**
 * The `css` option as a list, or `undefined` for no sheets.
 *
 * @internal
 */
export function sheetsOf(css: CssInput | readonly CssInput[] | undefined): CssInput[] | undefined {
  const sheets = css === undefined ? [] : isCssList(css) ? [...css] : [css];

  return sheets.length > 0 ? sheets : undefined;
}

/** Narrows the `css` option, which takes one entry or a list of them. */
function isCssList(css: CssInput | readonly CssInput[]): css is readonly CssInput[] {
  return Array.isArray(css);
}
