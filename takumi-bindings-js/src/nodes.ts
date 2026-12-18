import { declarationsText } from "./jsx/attributes";
import type {
  AttributeValue,
  ContainerNode,
  Declarations,
  Element,
  ImageNode,
  Node,
  NodeMetadata,
  TextNode,
} from "./types";

function applyMetadata(node: Node, props: Partial<NodeMetadata>) {
  if (props.tw) {
    node.tw = props.tw;
  }

  if (props.tagName !== undefined) {
    node.tagName = props.tagName;
  }

  if (props.className !== undefined) {
    node.className = props.className;
  }

  if (props.id !== undefined) {
    node.id = props.id;
  }

  if (props.dir !== undefined) {
    node.dir = props.dir;
  }

  if (props.lang !== undefined) {
    node.lang = props.lang;
  }

  if (props.attributes !== undefined) {
    node.attributes = props.attributes;
  }

  if (hasDeclarations(props.preset)) {
    node.preset = props.preset;
  }

  if (hasDeclarations(props.style)) {
    node.style = props.style;
  }
}

function hasDeclarations(declarations: Declarations | undefined): declarations is Declarations {
  return declarations !== undefined && Object.keys(declarations).length > 0;
}

export function container(props: Omit<ContainerNode, "type">): ContainerNode {
  const node: ContainerNode = {
    type: "container",
    children: props.children,
  };

  applyMetadata(node, props);

  return node;
}

export function text(props: Omit<TextNode, "type">): TextNode {
  const node: TextNode = {
    type: "text",
    text: props.text,
  };

  applyMetadata(node, props);

  return node;
}

export function image(props: Omit<ImageNode, "type">): ImageNode {
  const node: ImageNode = {
    type: "image",
    src: props.src,
    width: props.width,
    height: props.height,
  };

  applyMetadata(node, props);

  return node;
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
