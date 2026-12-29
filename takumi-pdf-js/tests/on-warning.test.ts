import { testWarnings } from "../../takumi-bindings-js/tests/on-warning";
import { PdfRenderer } from "takumi-pdf";

const renderer = new PdfRenderer();
testWarnings((source, options) => renderer.render(source, options));
