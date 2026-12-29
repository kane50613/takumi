import { workerData } from "node:worker_threads";
import { render } from "../../src";
import { documentOf, rendererFactory } from "./documents";

// Renders until the test terminates it.
const create = await rendererFactory(workerData.backend);
const renderer = create();

for (let seed: number = workerData.seed; ; seed++) {
  const { html, size } = documentOf(seed);
  await render(html, { ...size, renderer });
}
