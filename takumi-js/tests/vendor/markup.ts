import {
  callWithDispatcher,
  enterContext,
  getElementChildren,
  type RenderEnv,
} from "../../../takumi-helpers/src/jsx/dispatcher";
import {
  componentRenderer,
  isReactForwardRef,
  isReactMemo,
  isValidElement,
} from "../../../takumi-helpers/src/jsx/utils";
import { isEscapedHtml, resolveEscapedHtml } from "../../../takumi-bindings-js/src/escaped-html";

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

  const component = (children: unknown) => ({ type: "Component", props: { children } });
  const entered = enterContext(value, env);
  if (entered) {
    return component(await markup(entered.children, { ...env, contexts: entered.contexts }));
  }
  let type: unknown = value.type;
  while (isReactMemo(type)) {
    type = type.type;
  }
  const forward = isReactForwardRef(type) ? type : undefined;
  const call = forward ? (props: unknown) => forward.render(props, null) : componentRenderer(type);
  if (call) {
    return component(await markup(await callWithDispatcher(call, value.props, env), env));
  }
  const children = await markup(getElementChildren(value), env);
  return typeof type === "string"
    ? { type, props: { ...Object(value.props), children } }
    : children;
}
