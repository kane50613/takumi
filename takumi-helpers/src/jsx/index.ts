import { warn, type WarningOptions } from "../warning";
import type { ComponentProps, ReactElement, ReactNode } from "react";
import { container, image, text } from "../helpers";
import { rootResult, type ConvertedNodes } from "../root";
import type { Node, NodeMetadata, RgbaImage, ReactElementLike } from "../types";
import { NodeMetadataReader, type HtmlProps } from "./metadata";
export type { HtmlProps } from "./metadata";
import {
  callWithDispatcher,
  enterContext,
  getElementChildren,
  getProperty,
  type RenderEnv,
} from "./dispatcher";
import type { defaultStylePresets } from "./style-presets";
import { serializeSvg } from "./svg";
import { fromStaticMarkup } from "../html/markup";
import { isEscapedHtml, resolveEscapedHtml } from "./escaped-html";
import {
  isAsciiWhitespace,
  componentRenderer,
  isHtmlElement,
  isUnrenderedElement,
  isReactForwardRef,
  isFragmentLike,
  isReactMemo,
  isValidElement,
} from "./utils";

export * from "./style-presets";

declare module "react" {
  interface DOMAttributes<T> {
    tw?: string;
  }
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
  return {
    type: "img",
    props: { ...props, src: { width, height, data, premultiplied } },
    key: null,
  };
}

export interface FromJsxOptions extends WarningOptions {
  /** Style presets replacing Chromium's defaults, or `false` for none. */
  defaultStyles?: typeof defaultStylePresets | false;
  /**
   * The JSX prop name used to pass Tailwind classes.
   *
   * @default "tw"
   */
  tailwindClassesProperty?: string;
}

export interface FromJsxResult {
  node: Node;
  css: string[];
  /** @deprecated Use `css` instead. */
  stylesheets: string[];
}

export async function fromJsx(
  element: ReactNode | ReactElementLike,
  options?: FromJsxOptions,
): Promise<FromJsxResult> {
  const builder = new NodeBuilder(
    new NodeMetadataReader(options),
    new Map(),
    { current: 0 },
    options?.onWarning,
  );

  return rootResult(await builder.build(element), options?.onWarning);
}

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

function emptyResult(): ConvertedNodes {
  return { nodes: [], css: [] };
}

function nodeResult(node: Node): ConvertedNodes {
  return { nodes: [node], css: [] };
}

/**
 * Converts React elements into Takumi nodes with the context values and hook ids of one traversal,
 * and the value of the `<select>` it is inside.
 */
class NodeBuilder implements RenderEnv {
  constructor(
    private readonly metadata: NodeMetadataReader,
    readonly contexts: ReadonlyMap<unknown, unknown>,
    readonly ids: { current: number },
    readonly onWarning?: WarningOptions["onWarning"],
    private readonly selectValues?: ReadonlySet<string>,
    private readonly inPicture = false,
  ) {}

  async build(element: ReactNode | ReactElementLike): Promise<ConvertedNodes> {
    if (element === undefined || element === null || typeof element === "boolean") {
      return emptyResult();
    }

    // If element is a server component, wait for it to resolve first
    if (element instanceof Promise) return this.build(await element);

    if (isEscapedHtml(element)) {
      return fromStaticMarkup(await resolveEscapedHtml(element), this.metadata);
    }

    // If element is an iterable, collect the children
    if (typeof element === "object" && Symbol.iterator in element) return this.iterable(element);

    if (isValidElement(element)) return this.element(element);

    return nodeResult(text({ text: String(element), preset: this.metadata.presets?.span }));
  }

  private async element(element: ReactElementLike): Promise<ConvertedNodes> {
    const contextResult = this.tryContext(element);
    if (contextResult !== undefined) return contextResult;

    const render = componentRenderer(element.type);

    if (render) {
      return this.functionComponent(render, element.props);
    }

    const wrapperResult = this.tryWrapper(element);
    if (wrapperResult !== undefined) return wrapperResult;

    if (isFragmentLike(element)) {
      return this.children(element);
    }

    if (isHtmlElement(element, "style")) {
      const css = collectStyleText(getElementChildren(element));
      return {
        nodes: [],
        css: css && css.length > 0 ? [css] : [],
      };
    }

    if (isHtmlElement(element, "head")) {
      const children = await this.children(element);
      return {
        nodes: [],
        css: children.css,
      };
    }

    if (typeof element.type !== "string" || isUnrenderedElement(element.type)) {
      return emptyResult();
    }

    const metadata = this.elementMetadata(element);

    if (isHtmlElement(element, "br")) {
      return nodeResult(text({ text: "\n", preset: this.metadata.presets?.br, ...metadata }));
    }

    if (isHtmlElement(element, "img")) {
      const { src, srcSet } = element.props;
      // In a `<picture>`, a preceding `<source>` can give the image.
      if (!src && !srcSet && !this.inPicture) {
        if (this.onWarning) {
          warn(
            this.onWarning,
            "missing-image",
            "An <img> has no source. Set its `src` or `srcSet` prop.",
          );
        }
        throw new Error("Image element must have a 'src' or 'srcSet' prop.");
      }

      return nodeResult(image({ src: src || "", ...pixelDimensions(element.props), ...metadata }));
    }

    if (isHtmlElement(element, "svg")) {
      return nodeResult(
        image({
          src: await serializeSvg(element, this),
          ...pixelDimensions(element.props),
          ...metadata,
        }),
      );
    }

    const textChildren = foldedText(element);
    if (textChildren !== undefined) {
      return nodeResult(text({ text: textChildren, ...metadata }));
    }

    const children = await this.childBuilder(element.type, element.props).children(element);

    return {
      nodes: [container({ children: children.nodes, ...metadata })],
      css: children.css,
    };
  }

  private tryContext(element: ReactElementLike): Promise<ConvertedNodes> | undefined {
    const entered = enterContext(element, this);

    return entered && this.withContexts(entered.contexts).build(entered.children);
  }

  private tryWrapper(element: ReactElementLike): Promise<ConvertedNodes> | undefined {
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

  private withContexts(contexts: RenderEnv["contexts"]): NodeBuilder {
    if (contexts === this.contexts) {
      return this;
    }

    return new NodeBuilder(
      this.metadata,
      contexts,
      this.ids,
      this.onWarning,
      this.selectValues,
      this.inPicture,
    );
  }

  /**
   * The builder of the children of a `tag` element, with the `<select>` values they see and whether
   * a `<picture>` is their parent.
   */
  private childBuilder(tag: string, props: unknown): NodeBuilder {
    let selectValues = this.selectValues;
    if (tag === "select") {
      const value = getProperty(props, "value") ?? getProperty(props, "defaultValue");
      const values: unknown[] = Array.isArray(value) ? value : [value];

      selectValues = value == null ? undefined : new Set(values.map(String));
    } else if (selectValueBoundaries.has(tag)) {
      selectValues = undefined;
    }

    const inPicture = tag === "picture";
    if (selectValues === this.selectValues && inPicture === this.inPicture) {
      return this;
    }

    return new NodeBuilder(
      this.metadata,
      this.contexts,
      this.ids,
      this.onWarning,
      selectValues,
      inPicture,
    );
  }

  /** Whether an `<option>` is selected, as React DOM's `pushStartOption` decides. */
  private optionSelected(props: HtmlProps): boolean {
    if (!this.selectValues) {
      return Boolean(props.selected);
    }

    const value = props.value == null ? optionText(props.children) : String(props.value);

    return this.selectValues.has(value);
  }

  private async functionComponent(
    component: (props: unknown) => ReactNode,
    props: unknown,
  ): Promise<ConvertedNodes> {
    return this.build(await callWithDispatcher(component, props, this));
  }

  private children(element: ReactElementLike): Promise<ConvertedNodes> {
    const children = getElementChildren(element);
    if (children === undefined) {
      return Promise.resolve(emptyResult());
    }

    return this.build(children);
  }

  private async iterable(iterable: Iterable<ReactNode>): Promise<ConvertedNodes> {
    const groupedResults: ConvertedNodes[] = [];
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

    return {
      nodes: groupedResults.flatMap((group) => group.nodes),
      css: groupedResults.flatMap((group) => group.css),
    };
  }

  private elementMetadata(element: ReactElementLike): NodeMetadata {
    const props = this.attributeProps(element.type, element.props as HtmlProps);
    const style = props.style;

    return this.metadata.read(
      typeof element.type === "string" ? element.type : undefined,
      props,
      props.className ?? props.class,
      typeof style === "object" && style !== null ? style : undefined,
    );
  }

  /** The props of a `type` element React DOM writes attributes for, with `selected` as its `<select>` decides. */
  private attributeProps(type: unknown, props: HtmlProps): HtmlProps {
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

/** `width` and `height` given in pixels. The renderer reads every other length from the attributes. */
function pixelDimensions({
  width,
  height,
}: {
  width?: number | string;
  height?: number | string;
}): { width?: number; height?: number } {
  return { width: pixels(width), height: pixels(height) };
}

function pixels(value: number | string | undefined): number | undefined {
  return typeof value === "number" && Number.isFinite(value) && value >= 0 ? value : undefined;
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

/** The text an element folds into itself, its children as one string unless that is only white space. */
function foldedText(element: ReactElementLike): string | undefined {
  const text = collectText(element);

  return text === undefined || isAsciiWhitespace(text) ? undefined : text;
}

/** An element's children as one string, when they are all text; fragments are looked through. */
function collectText(element: ReactElementLike): string | undefined {
  const children = getElementChildren(element);

  if (typeof children === "string") return children;
  if (typeof children === "number") return String(children);

  if (isEscapedHtml(children)) {
    return;
  }

  if (isIterable(children)) {
    return collectTextFromIterable(children);
  }

  if (isValidElement(children) && isFragmentLike(children)) {
    return collectText(children);
  }
}

/** Joins string and number children; `undefined` when empty or when any child is neither. */
function collectTextFromIterable(children: Iterable<unknown>): string | undefined {
  let text: string | undefined;

  for (const child of children) {
    if (typeof child !== "string" && typeof child !== "number") return;

    text = (text ?? "") + child;
  }

  return text;
}

function collectStyleText(node: unknown): string | undefined {
  if (typeof node === "string") return node;
  if (typeof node === "number") return String(node);
  if (
    node === null ||
    node === undefined ||
    typeof node === "boolean" ||
    typeof node === "symbol"
  ) {
    return "";
  }

  if (isIterable(node)) {
    return collectStyleTextFromIterable(node);
  }

  if (!isValidElement(node)) return;

  return collectStyleText(getElementChildren(node));
}

function collectStyleTextFromIterable(children: Iterable<unknown>): string | undefined {
  const chunks: string[] = [];

  for (const child of children) {
    const chunk = collectStyleText(child);
    if (chunk === undefined) return;
    chunks.push(chunk);
  }

  return chunks.join("");
}
