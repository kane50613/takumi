import { container, image, text } from "../helpers";
import type { ConvertedNodes } from "../root";
import type { Declarations, Node } from "../types";
import { NodeMetadataReader } from "../jsx/metadata";
import { isAsciiWhitespace, isUnrenderedElement } from "../jsx/utils";
import { decodeHtmlEntities } from "./entities";
import {
  type MarkupElement,
  type MarkupNode,
  type MarkupText,
  parseMarkup,
  writeElement,
} from "./parse";

/** Converts HTML into nodes, `<style>` contents into stylesheets, and `<img>` and `<svg>` into images. */
export function fromStaticMarkup(
  markup: string,
  metadata: NodeMetadataReader = new NodeMetadataReader(),
): ConvertedNodes {
  return new NodeBuilder(metadata).build(parseMarkup(markup));
}

class NodeBuilder {
  private readonly css: string[] = [];

  constructor(private readonly metadata: NodeMetadataReader) {}

  build(markup: MarkupNode[]): ConvertedNodes {
    return { nodes: this.nodes(markup), css: this.css };
  }

  private nodes(children: MarkupNode[], parent?: string): Node[] {
    const nodes: Node[] = [];

    for (const child of children) {
      this.append(child, nodes, parent);
    }

    return nodes;
  }

  private append(element: MarkupNode, nodes: Node[], parent?: string): void {
    if ("value" in element) {
      nodes.push(text({ text: textOf(element), preset: this.metadata.presets?.span }));
      return;
    }

    if (element.name === "style") {
      const content = element.children
        .map((child) => ("value" in child ? child.value : ""))
        .join("");

      if (content) {
        this.css.push(content);
      }
      return;
    }

    if (element.name === "head") {
      this.nodes(element.children);
      return;
    }

    const metadata = this.elementMetadata(element);
    if (element.name === "br") {
      nodes.push(text({ text: "\n", preset: this.metadata.presets?.br, ...metadata }));
      return;
    }

    if (element.name === "img") {
      const src = element.attributes.src;
      // In a `<picture>`, a preceding `<source>` can give the image.
      if (!src && !element.attributes.srcset && parent !== "picture") {
        throw new Error("Image element must have a 'src' or 'srcset' attribute.");
      }

      nodes.push(image({ src: decodeHtmlEntities(src ?? ""), ...metadata }));
      return;
    }

    if (isUnrenderedElement(element.name)) {
      return;
    }

    if (element.name === "svg") {
      nodes.push(image({ src: writeElement(element), ...metadata }));
      return;
    }

    const [first] = element.children;
    const decodedText =
      element.children.length === 1 && first && "value" in first ? textOf(first) : "";

    if (!isAsciiWhitespace(decodedText)) {
      nodes.push(text({ text: decodedText, ...metadata }));
      return;
    }

    nodes.push(container({ children: this.nodes(element.children, element.name), ...metadata }));
  }

  private elementMetadata(element: MarkupElement) {
    const props = decodeAttributeMap(element.attributes);

    return this.metadata.read(
      element.name,
      props,
      props.class,
      typeof props.style === "string" ? parseInlineStyle(props.style) : undefined,
    );
  }
}

function textOf({ value, raw }: MarkupText): string {
  return raw ? value : decodeHtmlEntities(value);
}

function decodeAttributeMap(attributes: Record<string, string>): Record<string, string> {
  const decodedAttributes: Record<string, string> = {};

  for (const name in attributes) {
    const value = attributes[name];
    if (value !== undefined) {
      decodedAttributes[name] = decodeHtmlEntities(value);
    }
  }

  return decodedAttributes;
}

function parseInlineStyle(styleText: string): Declarations | undefined {
  const style: Record<string, string> = {};
  let start = 0;
  let colon = -1;
  let depth = 0;

  const commit = (end: number) => {
    if (colon < 0) {
      return;
    }

    const name = styleText.slice(start, colon).trim();
    const value = styleText.slice(colon + 1, end).trim();

    if (name && value) {
      style[cssPropertyToJsProperty(name)] = value;
    }
  };

  for (let index = 0; index < styleText.length; index += 1) {
    const character = styleText[index];

    if (character === "\\") {
      index += 1;
    } else if (character === '"' || character === "'") {
      index = skipQuoted(styleText, index);
    } else if (character === "/" && styleText[index + 1] === "*") {
      index = skipComment(styleText, index);
    } else if (character === "(") {
      depth += 1;
    } else if (character === ")") {
      depth = Math.max(0, depth - 1);
    } else if (depth > 0) {
      continue;
    } else if (character === ":" && colon < 0) {
      colon = index;
    } else if (character === ";") {
      commit(index);
      start = index + 1;
      colon = -1;
    }
  }

  commit(styleText.length);

  return Object.keys(style).length > 0 ? style : undefined;
}

function skipQuoted(styleText: string, start: number): number {
  const quote = styleText[start];

  for (let index = start + 1; index < styleText.length; index += 1) {
    if (styleText[index] === "\\") {
      index += 1;
    } else if (styleText[index] === quote) {
      return index;
    }
  }

  return styleText.length;
}

function skipComment(styleText: string, start: number): number {
  const end = styleText.indexOf("*/", start + 2);

  return end < 0 ? styleText.length : end + 1;
}

function cssPropertyToJsProperty(property: string): string {
  if (property.startsWith("--")) {
    return property;
  }

  return property.replace(/-([a-z])/g, (_, character: string) => character.toUpperCase());
}
