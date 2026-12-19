import { expect, test } from "bun:test";
import type * as errors from "../src/error";
import { isTakumiError, TakumiError } from "../src/error";

test("recognizes an error from another copy of the module", async () => {
  const copy: typeof errors = await import(`../src/error?copy=${Date.now()}`);
  const error = new copy.TakumiError("warnings", "from another copy");

  expect(error).not.toBeInstanceOf(TakumiError);
  expect(isTakumiError(error)).toBe(true);
  expect(isTakumiError(new Error("plain"))).toBe(false);
});
