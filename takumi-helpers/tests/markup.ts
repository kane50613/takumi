import { fromStaticMarkup } from "../src/html/markup";
import type { FromJsxResult } from "../src/jsx";
import { rootResult } from "../src/root";

/** The tree the JSX converter builds from `html`, as it does for `dangerouslySetInnerHTML`. */
export function fromMarkup(html: string): FromJsxResult {
  return rootResult(fromStaticMarkup(html.trim()));
}
