import { declarationsText } from "./jsx/attributes";
import type {
  AttributeValue,
  Child,
  ContainerNode,
  Declarations,
  Element,
  ImageNode,
  Node,
  TextNode,
} from "./types";

/**
 * An element that holds `children`.
 *
 * @deprecated Write an element tree, JSX, or HTML instead. Removed in v4.
 */
export function container({
  children,
  ...props
}: Omit<ContainerNode, "type" | "children"> & { children?: Child }): Element {
  return { ...fromV2Node({ type: "container", ...props }), children };
}

/**
 * An element that holds one text.
 *
 * @deprecated Write an element tree, JSX, or HTML instead. Removed in v4.
 */
export function text(text: string, style?: Declarations): Element;
export function text(props: Omit<TextNode, "type">): Element;
export function text(props: Omit<TextNode, "type"> | string, style?: Declarations): Element {
  return fromV2Node({
    type: "text",
    ...(typeof props === "string" ? { text: props, style } : props),
  });
}

/**
 * An `img` element.
 *
 * @deprecated Write an element tree, JSX, or HTML instead. Removed in v4.
 */
export function image(props: Omit<ImageNode, "type">): Element {
  return fromV2Node({ type: "image", ...props });
}

/**
 * The element tree a v2 node tree stands for. A node without a `tagName` becomes a `span`, whose
 * only default style is the initial `display: inline` a v2 node had, and a `tagName` brings the
 * default styles its tag has in HTML. A `preset` becomes declarations ahead of `style`.
 *
 * @deprecated Write element trees, or JSX, instead. Removed in v4.
 */
export function fromV2Node(node: Node): Element {
  const attributes: Record<string, AttributeValue> = { ...node.attributes };
  const style = [declarationsText(node.preset), declarationsText(node.style)]
    .filter((text) => text !== undefined)
    .join(";");

  const lifted: [name: string, value: string | undefined][] = [
    ["class", node.className],
    ["id", node.id],
    ["dir", node.dir],
    ["lang", node.lang],
    ["tw", node.tw],
  ];

  for (const [name, value] of lifted) {
    if (value !== undefined) {
      attributes[name] = value;
    }
  }

  const element: Element = {
    tagName: node.tagName ?? (node.type === "image" ? "img" : "span"),
    attributes,
    style: style === "" ? undefined : style,
  };

  switch (node.type) {
    case "container":
      element.children = node.children?.map(fromV2Node);
      break;
    case "text":
      element.children = node.text;
      break;
    case "image":
      attributes.src = node.src;

      if (node.width !== undefined) {
        attributes.width = node.width;
      }

      if (node.height !== undefined) {
        attributes.height = node.height;
      }
      break;
  }

  return element;
}
