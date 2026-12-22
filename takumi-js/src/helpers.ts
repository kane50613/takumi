// What 2.x node trees need, apart from the main entry so that v4 can drop this file alone.

export * from "./index";
export { container, fromV2Node, image, text } from "@takumi-rs/bindings-js/nodes";
export type { ContainerNode, ImageNode, Node, TextNode } from "@takumi-rs/bindings-js/tools";
