import type { ComponentProps, ReactElement, ReactNode } from "react";
import type { HtmlChild, RgbaImage, ReactElementLike, TakumiWarning } from "../types";
import { reporter } from "../warning";
import { elementAttributes } from "./attributes";
import { callWithDispatcher, getProperty, readContext, type RenderEnv } from "./dispatcher";
import { isEscapedHtml, resolveEscapedHtml } from "../escaped-html";
import {
  componentRenderer,
  isFunctionComponent,
  isReactForwardRef,
  isFragmentLike,
  isReactMemo,
  isValidElement,
  REACT_ELEMENT_TYPE,
} from "./utils";

declare module "react" {
  interface DOMAttributes<T> {
    tw?: string;
  }
}

/**
 * An element the JSX front end emits. Its attribute values stay `unknown` past the types React
 * DOM writes, since only the renderer can tell image data.
 */
export interface JsxElement {
  tagName: string;
  attributes: Record<string, unknown>;
  style?: string;
  children: JsxChild[];
}

/** A child the JSX front end emits. */
export type JsxChild = JsxElement | HtmlChild | string;

/**
 * The children this module emitted, which pass through when `fromJsx` output is rendered as JSX
 * again. No other object does, so one interpolated into JSX can never inject markup or fetches.
 */
const ownChildren = new WeakSet<object>();

function own<T extends JsxElement | HtmlChild>(child: T): T {
  ownChildren.add(child);

  return child;
}

function isOwnChild(node: object): node is JsxElement | HtmlChild {
  return ownChildren.has(node);
}

export type BitmapProps = RgbaImage & Omit<ComponentProps<"img">, "src" | "width" | "height">;

type BitmapImgProps = Omit<BitmapProps, keyof RgbaImage> & { src: RgbaImage };

/** An `<img>` fed by raw RGBA pixels instead of an encoded file. */
export function Bitmap({
  width,
  height,
  data,
  premultiplied,
  ...props
}: BitmapProps): ReactElement<BitmapImgProps, "img"> {
  // An element as `createElement` makes one, so the builder reads it as it reads any `<img>`.
  const element: { $$typeof: symbol; type: "img"; props: BitmapImgProps; key: null } = {
    $$typeof: REACT_ELEMENT_TYPE,
    type: "img",
    props: { ...props, src: { width, height, data, premultiplied } },
    key: null,
  };

  return element;
}

export interface FromJsxOptions {
  /**
   * The JSX prop name used to pass Tailwind classes.
   *
   * @default "tw"
   */
  tailwindClassesProperty?: string;
  /** Receives each warning the conversion gives, which then does not reach the logger. */
  onWarning?: (warning: TakumiWarning) => void;
}

/**
 * The element tree JSX renders to, as React DOM would write it: components rendered, context and
 * hooks resolved, and props written as attributes. A list holds the roots in order.
 */
export async function fromJsx(element: unknown, options?: FromJsxOptions): Promise<JsxChild[]> {
  const builder = new ElementBuilder(
    options?.tailwindClassesProperty ?? "tw",
    reporter(options?.onWarning),
    new Map(),
    { current: 0 },
  );

  return builder.build(element);
}

const REACT_CONTEXT_TYPE = Symbol.for("react.context");
const REACT_PROVIDER_TYPE = Symbol.for("react.provider");
const REACT_CONSUMER_TYPE = Symbol.for("react.consumer");

const MAX_CONCURRENT_ITERABLE_RESOLUTION = 8;

/** The elements whose descendants React DOM's `getChildFormatContext` gives no `<select>` value. */
const selectValueBoundaries = new Set([
  "noscript",
  "picture",
  "math",
  "foreignObject",
  "table",
  "thead",
  "tbody",
  "tfoot",
  "colgroup",
  "tr",
]);

/**
 * Renders React elements into element tree children with the context values and hook ids of one
 * traversal, and the value of the `<select>` it is inside.
 */
class ElementBuilder implements RenderEnv {
  constructor(
    private readonly tailwindProp: string,
    private readonly report: (warnings: TakumiWarning[]) => void,
    readonly contexts: ReadonlyMap<unknown, unknown>,
    readonly ids: { current: number },
    private readonly selectValue?: unknown,
  ) {}

  /**
   * The children `node` renders to, told apart by the marks their owners give them: text, Hono's
   * escaped markup, an iterable, a React or Preact element, or a child this module emitted before.
   * Any other object throws, as React throws for one.
   */
  async build(node: unknown): Promise<JsxChild[]> {
    if (node === undefined || node === null || typeof node === "boolean") {
      return [];
    }

    if (typeof node === "string") {
      return [node];
    }

    if (typeof node === "number" || typeof node === "bigint") {
      return [String(node)];
    }

    // A server component resolves first.
    if (node instanceof Promise) {
      return this.build(await node);
    }

    if (isEscapedHtml(node)) {
      return [own({ html: await resolveEscapedHtml(node) })];
    }

    if (isIterable(node)) {
      return this.iterable(node);
    }

    if (isValidElement(node)) {
      return this.element(node);
    }

    if (typeof node === "object" && isOwnChild(node)) {
      return [node];
    }

    throw new TypeError(
      `Objects are not valid as a JSX child (found ${typeof node === "object" ? "an object" : `a ${typeof node}`}).`,
    );
  }

  private async element(element: ReactElementLike): Promise<JsxChild[]> {
    const contextResult = this.tryContext(element);
    if (contextResult !== undefined) {
      return contextResult;
    }

    const render = componentRenderer(element.type);

    if (render) {
      return this.functionComponent(render, element.props);
    }

    const wrapperResult = this.tryWrapper(element);
    if (wrapperResult !== undefined) {
      return wrapperResult;
    }

    if (isFragmentLike(element)) {
      return this.children(element);
    }

    if (typeof element.type !== "string") {
      return [];
    }

    return [await this.hostElement(element.type, element)];
  }

  /** A `tag` element with the attributes React DOM writes for its props, and its children. */
  private async hostElement(tag: string, element: ReactElementLike): Promise<JsxElement> {
    const props = propsOf(element);
    const { attributes, style } = elementAttributes(
      tag,
      this.attributeProps(tag, props),
      this.tailwindProp,
      this.report,
    );
    const innerHtml = getProperty(props.dangerouslySetInnerHTML, "__html");
    const children =
      typeof innerHtml === "string"
        ? [own({ html: innerHtml })]
        : await this.childBuilder(tag, props).children(element);

    return own({ tagName: tag, attributes, style, children });
  }

  /**
   * Resolves context providers and consumers. A `react.context` type is a provider on React 19
   * and a consumer on 18, told apart by its render-prop children.
   */
  private tryContext(element: ReactElementLike): Promise<JsxChild[]> | undefined {
    const type = element.type;
    if (typeof type !== "object" || type === null) return;

    const tag = getProperty(type, "$$typeof");

    if (tag === REACT_PROVIDER_TYPE) {
      return this.childrenWithContext(element, getProperty(type, "_context"));
    }

    if (tag === REACT_CONSUMER_TYPE) {
      return this.consumer(element, getProperty(type, "_context") ?? type);
    }

    if (tag === REACT_CONTEXT_TYPE) {
      if (typeof getElementChildren(element) === "function") {
        return this.consumer(element, type);
      }

      return this.childrenWithContext(element, type);
    }
  }

  private tryWrapper(element: ReactElementLike): Promise<JsxChild[]> | undefined {
    if (isReactForwardRef(element.type)) {
      const { render } = element.type;
      return this.functionComponent((props) => render(props, null), element.props);
    }

    if (isReactMemo(element.type)) {
      const innerType = element.type.type;
      const render = componentRenderer(innerType);

      if (render) {
        return this.functionComponent(render, element.props);
      }

      return this.element({ ...element, type: innerType });
    }
  }

  private childrenWithContext(element: ReactElementLike, context: unknown): Promise<JsxChild[]> {
    const contexts = new Map(this.contexts);
    contexts.set(context, getProperty(element.props, "value"));

    return new ElementBuilder(
      this.tailwindProp,
      this.report,
      contexts,
      this.ids,
      this.selectValue,
    ).children(element);
  }

  /** The builder of the children of a `tag` element, with the `<select>` value they see. */
  private childBuilder(tag: string, props: unknown): ElementBuilder {
    if (tag === "select") {
      const value = getProperty(props, "value") ?? getProperty(props, "defaultValue");

      return new ElementBuilder(this.tailwindProp, this.report, this.contexts, this.ids, value);
    }

    if (selectValueBoundaries.has(tag) && this.selectValue != null) {
      return new ElementBuilder(this.tailwindProp, this.report, this.contexts, this.ids);
    }

    return this;
  }

  /** Whether an `<option>` is selected, as React DOM's `pushStartOption` decides. */
  private optionSelected(props: Record<string, unknown>): boolean {
    if (this.selectValue == null) {
      return Boolean(props.selected);
    }

    const value = props.value == null ? optionText(props.children) : String(props.value);
    const selectValues: unknown[] = Array.isArray(this.selectValue)
      ? this.selectValue
      : [this.selectValue];

    return selectValues.some((selectValue) => String(selectValue) === value);
  }

  private consumer(element: ReactElementLike, context: unknown): Promise<JsxChild[]> {
    const children = getElementChildren(element);
    if (!isFunctionComponent(children)) return this.children(element);

    return this.build(children(readContext(this, context)));
  }

  private async functionComponent(
    component: (props: unknown) => ReactNode,
    props: unknown,
  ): Promise<JsxChild[]> {
    return this.build(await callWithDispatcher(component, props, this));
  }

  private children(element: ReactElementLike): Promise<JsxChild[]> {
    const children = getElementChildren(element);
    if (children === undefined) {
      return Promise.resolve([]);
    }

    return this.build(children);
  }

  private async iterable(iterable: Iterable<unknown>): Promise<JsxChild[]> {
    const groupedResults: JsxChild[][] = [];
    const inFlight = new Set<Promise<void>>();
    let index = 0;

    for (const element of iterable) {
      const currentIndex = index++;
      const task = this.build(element)
        .then((nodes) => {
          groupedResults[currentIndex] = nodes;
        })
        .finally(() => inFlight.delete(task));

      inFlight.add(task);

      if (inFlight.size >= MAX_CONCURRENT_ITERABLE_RESOLUTION) {
        await Promise.race(inFlight);
      }
    }

    await Promise.all(inFlight);

    return groupedResults.flat();
  }

  /** The props of a `type` element React DOM writes attributes for, with `selected` as its `<select>` decides. */
  private attributeProps(type: string, props: Record<string, unknown>): Record<string, unknown> {
    if (type === "select") {
      const { value: _value, defaultValue: _defaultValue, ...attributes } = props;

      return attributes;
    }

    if (type === "option") {
      return { ...props, selected: this.optionSelected(props) };
    }

    return props;
  }
}

function getElementChildren(element: ReactElementLike): unknown {
  return getProperty(element.props, "children");
}

/** An `<option>`'s children joined into its value, as React DOM's `flattenOptionChildren` joins them. */
function optionText(children: unknown): string {
  if (children == null || typeof children === "boolean") {
    return "";
  }

  if (isIterable(children)) {
    return Array.from(children, optionText).join("");
  }

  return String(children);
}

function isIterable(value: unknown): value is Iterable<unknown> {
  return typeof value === "object" && value !== null && Symbol.iterator in value;
}

/** An element's props as the record JSX gives a host element. */
function propsOf(element: ReactElementLike): Record<string, unknown> {
  const props: unknown = element.props;

  return typeof props === "object" && props !== null ? { ...props } : {};
}
