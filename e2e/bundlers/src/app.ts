import type { Node } from "takumi-js";

/** The node every cell renders. */
export const square: Node = {
  type: "container",
  style: { width: 200, height: 100, backgroundColor: "#F48120", color: "white", fontSize: 32 },
  children: [{ type: "text", text: "Hello" }],
};

export const size = { width: 200, height: 100 };

export function pngResponse(png: Uint8Array<ArrayBuffer>): Response {
  return new Response(png, { headers: { "content-type": "image/png" } });
}
