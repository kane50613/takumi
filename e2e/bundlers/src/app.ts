import { render } from "takumi-js";

/** The PNG every cell renders, from the WASM `module` when one is given. */
export async function renderPng(module?: WebAssembly.Module): Promise<Response> {
  const png = await render(
    {
      type: "container",
      style: { width: 200, height: 100, backgroundColor: "#F48120", color: "white", fontSize: 32 },
      children: [{ type: "text", text: "Hello" }],
    },
    { width: 200, height: 100, module },
  );

  return new Response(png, { headers: { "content-type": "image/png" } });
}

export function handle(): Promise<Response> {
  return renderPng();
}
