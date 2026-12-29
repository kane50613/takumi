import { testWarnings, testRasterWarnings } from "../../takumi-bindings-js/tests/on-warning";
import { Renderer, type PreparedSource } from "../src/export";

const renderer = new Renderer();
const size = { width: 24, height: 24 };

testWarnings((source, options) => renderer.render(source, { ...size, ...options }));

testRasterWarnings<PreparedSource>(renderer);
