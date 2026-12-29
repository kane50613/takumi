import { workerData } from "node:worker_threads";
import { render } from "../../src";
import { documentOf, rendererClass } from "./documents";

// Renders until the test terminates it.
const Renderer = await rendererClass(workerData.backend);
const renderer = new Renderer();

for (let seed: number = workerData.seed; ; seed++) {
  const { html, size } = documentOf(seed);
  await render(html, { ...size, renderer });
}
