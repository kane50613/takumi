import { type Element, render } from "takumi-js";

/** The element every cell renders. */
export const square: Element = {
  tagName: "div",
  style: "width: 200px; height: 100px; background-color: #F48120; color: white; font-size: 32px",
  children: "Hello",
};

export const size = { width: 200, height: 100 };

export function pngResponse(png: Uint8Array<ArrayBuffer>): Response {
  return new Response(png, { headers: { "content-type": "image/png" } });
}

/** The PNG every cell serves, from the backend the bundler's export conditions pick. */
export async function handle(): Promise<Response> {
  return pngResponse(await render(square, size));
}
