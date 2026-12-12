import { render } from "takumi-js/wasm";
import { pngResponse, size, square } from "./app";

/** The PNG a cell renders, from the WASM `module` when one is given. */
export async function renderPng(module?: WebAssembly.Module): Promise<Response> {
  return pngResponse(await render(square, { ...size, module }));
}

export function handle(): Promise<Response> {
  return renderPng();
}
