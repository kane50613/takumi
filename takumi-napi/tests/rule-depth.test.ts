import { testRuleDepth } from "../../takumi-bindings-js/tests/rule-depth";
import { Renderer } from "../src/export";

const renderer = new Renderer();
testRuleDepth((css) =>
  renderer.render("<div></div>", { width: 1, height: 1, format: "raw", css: [css] }),
);
