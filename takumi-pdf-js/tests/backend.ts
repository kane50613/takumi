// Whether `takumi-pdf` renders on the native binding here, as it does wherever `@takumi-rs/core`
// has a binary, or falls back to wasm like browsers and workerd.
export const native: boolean = await import("@takumi-rs/core").then(
  (core) => typeof core.PdfBindingRenderer?.prototype.renderPdf === "function",
  () => false,
);
