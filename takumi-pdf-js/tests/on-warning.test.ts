import { expect } from "bun:test";
import { testWarnings } from "../../takumi-bindings-js/tests/on-warning";
import { PdfRenderer, type TakumiWarning } from "takumi-pdf";

const renderer = new PdfRenderer();
const initialWarnings: TakumiWarning[] = await import("@takumi-rs/core").then(
  () => [],
  () => [
    {
      code: "backend-fallback",
      message: expect.stringContaining("@takumi-rs/core did not load"),
    },
  ],
);
testWarnings((source, options) => renderer.render(source, options), "render", initialWarnings);
