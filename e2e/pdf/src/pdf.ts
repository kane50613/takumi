import { readFileSync } from "node:fs";
import { render } from "takumi-pdf";

/** The binding this process loaded, from the files Linux mapped for it. */
function backend(): "native" | "wasm" {
  return /\/core\.[\w-]+\.node$/m.test(readFileSync("/proc/self/maps", "utf8")) ? "native" : "wasm";
}

export async function handle(): Promise<Response> {
  const pdf = await render({
    type: "container",
    style: { width: 200, height: 100, backgroundColor: "#F48120" },
    children: [],
  });

  return new Response(pdf, {
    headers: { "content-type": "application/pdf", "x-backend": backend() },
  });
}
