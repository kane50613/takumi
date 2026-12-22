import { expect, test } from "bun:test";
import type * as errors from "../src/error";
import { TakumiError } from "../src/error";

test("recognizes an error from another copy of the module", async () => {
  const copy: typeof errors = await import(`../src/error?copy=${Date.now()}`);
  const error = new copy.TakumiError("internal", "from another copy");

  expect(error.constructor).not.toBe(TakumiError);
  expect(error).toBeInstanceOf(TakumiError);
  expect(new Error("plain")).not.toBeInstanceOf(TakumiError);
});
