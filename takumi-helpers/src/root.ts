import { container, percentage } from "./helpers";
import type { FromJsxResult } from "./jsx";
import type { Node } from "./types";

/** Converted top-level nodes and the stylesheets collected on the way. */
export interface ConvertedNodes {
  nodes: Node[];
  css: string[];
}

/** Wraps converted nodes in one root. */
export function rootResult({ nodes, css }: ConvertedNodes): FromJsxResult {
  return { node: rootNode(nodes), css };
}

function rootNode(nodes: Node[]): Node {
  if (nodes.length === 1 && nodes[0]) return nodes[0];

  if (nodes.length === 0) return container({});

  return container({
    children: nodes,
    style: {
      display: "block",
      width: percentage(100),
      height: percentage(100),
    },
  });
}
