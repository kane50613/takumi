import { paint } from "takumi-js/paint";
import { render } from "takumi-js/wasm";
import { render as renderPdf } from "takumi-js/wasm/pdf";
import { pngResponse, size, square } from "./app";

/** Writes an SVG, a PDF, and a paint tree before the PNG, so a chunk that fails to load fails the cell. */
async function handle(): Promise<Response> {
  const [svg, pdf, tree] = await Promise.all([
    render(square, { ...size, format: "svg" }),
    renderPdf(square),
    paint(square, size),
  ]);
  const pdfMagic = new TextDecoder().decode(pdf.subarray(0, 5));

  if (!svg.startsWith("<svg") || pdfMagic !== "%PDF-" || tree.nodes.length === 0) {
    return new Response(`svg ${svg.slice(0, 4)}, pdf ${pdfMagic}, ${tree.nodes.length} nodes`, {
      status: 500,
    });
  }

  return pngResponse(await render(square, size));
}

export default { fetch: handle };
