import type * as pdf from "takumi-js/pdf";

// The entry the PDF tests render on: `takumi-js/pdf` on the native addon where CI built it and sets
// `TAKUMI_PDF_NATIVE`, else `takumi-js/wasm/pdf`.
export const native: boolean = process.env.TAKUMI_PDF_NATIVE === "1";

const entry: typeof pdf = native
  ? await import("takumi-js/pdf")
  : await import("takumi-js/wasm/pdf");

export const cache: typeof pdf.cache = entry.cache;
export const createRenderer: typeof pdf.createRenderer = entry.createRenderer;
export const render: typeof pdf.render = entry.render;
export const PageNumber: typeof pdf.PageNumber = entry.PageNumber;
export const TotalPages: typeof pdf.TotalPages = entry.TotalPages;
