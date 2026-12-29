import { testWarnings } from "../../takumi-bindings-js/tests/on-warning";
import { Painter } from "takumi-paint";

const painter = new Painter();
testWarnings(async (source, options) => {
  const tree = await painter.paint(source, { width: 24, height: 24, ...options });
  tree.free();
});
