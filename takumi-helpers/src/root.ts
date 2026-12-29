import { warn, type WarningOptions } from "./warning";
import { container, percentage } from "./helpers";
import type { FromJsxResult } from "./jsx";
import type { Node } from "./types";

/** Converted top-level nodes and the stylesheets collected on the way. */
export interface ConvertedNodes {
  nodes: Node[];
  css: string[];
}

let warnedStylesheets = false;

/** Wraps converted nodes in one root, with `stylesheets` as a hidden, deprecated alias of `css`. */
export function rootResult(
  { nodes, css }: ConvertedNodes,
  onWarning?: WarningOptions["onWarning"],
): FromJsxResult {
  const result = {
    node: rootNode(nodes),
    css,
    get stylesheets() {
      if (onWarning || !warnedStylesheets) {
        if (!onWarning) {
          warnedStylesheets = true;
        }
        warn(
          onWarning,
          "deprecated-option",
          "the `stylesheets` result field is deprecated, use `css` instead.",
        );
      }

      return css;
    },
  };

  Object.defineProperty(result, "stylesheets", { enumerable: false });

  return result;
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
