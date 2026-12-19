import { expect, test } from "bun:test";
import { isTakumiError, render } from "../src";

const quiet = { width: 20, height: 20, onWarning: () => {} };

test("strict rejects a render whose characters no font draws", async () => {
  const error = await render(<div>中</div>, { ...quiet, strict: ["missing-glyph"] }).catch(
    (caught: unknown) => caught,
  );

  expect(isTakumiError(error) && error.code).toBe("warnings");
  expect(await render(<div>中</div>, quiet)).toBeInstanceOf(Uint8Array);
});
