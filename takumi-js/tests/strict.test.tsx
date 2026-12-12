import { expect, test } from "bun:test";
import { isTakumiError, logger, render } from "../src";

test("strict rejects a render whose characters no font draws", async () => {
  logger.configure({ handler: () => {} });

  try {
    const error = await render(<div>中</div>, {
      width: 20,
      height: 20,
      strict: ["missing-glyph"],
    }).catch((caught: unknown) => caught);

    expect(isTakumiError(error) && error.code).toBe("warnings");
    expect(await render(<div>中</div>, { width: 20, height: 20 })).toBeInstanceOf(Uint8Array);
  } finally {
    logger.configure({ handler: undefined });
  }
});
