import { Renderer } from "../../src/export";

const warnings: string[] = [];

console.warn = (message: unknown) => {
  warnings.push(String(message));
};

await new Renderer().render("<div></div>", {
  width: 4,
  height: 4,
  css: ["div { worker-property: 1 }"],
});
await new Promise((resolve) => setImmediate(resolve));

postMessage(warnings.join(" "));
