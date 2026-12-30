import {
  expandElement,
  getElementChildren,
  type RenderEnv,
} from "../../../takumi-helpers/src/jsx/dispatcher";
import { isFragmentLike, isValidElement } from "../../../takumi-helpers/src/jsx/utils";
import { isEscapedHtml, resolveEscapedHtml } from "../../../takumi-helpers/src/jsx/escaped-html";

function isIterable(value: object): value is Iterable<unknown> {
  return Symbol.iterator in value;
}

/**
 * `input` as JSON, with its components called and its elements left for each version to convert.
 * `revive` in `replay.ts` reads it.
 */
export async function markup(
  input: unknown,
  env: RenderEnv = { contexts: new Map(), ids: { current: 0 } },
): Promise<unknown> {
  const value = await input;
  if (isEscapedHtml(value)) {
    return { isEscaped: true, html: await resolveEscapedHtml(value) };
  }
  if (typeof value !== "object" || value === null) {
    return value;
  }
  if (isIterable(value)) {
    return Promise.all(Array.from(value, (child) => markup(child, env)));
  }
  if (!isValidElement(value) || !("props" in value)) {
    return value;
  }

  // A fragment stays out of the way of the text beside it, so it leaves its children bare.
  const expanded = isFragmentLike(value) ? undefined : expandElement(value, env);

  if (expanded) {
    const children = await markup(expanded.children, { ...env, contexts: expanded.contexts });

    return { type: "Component", props: { children } };
  }

  const { type } = value;
  const children = await markup(getElementChildren(value), env);
  return typeof type === "string"
    ? { type, props: { ...Object(value.props), children } }
    : children;
}
