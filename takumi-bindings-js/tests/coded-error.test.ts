import { expect, test } from "bun:test";
import { codedError, isTakumiError } from "../src/error";

test("a binding error with a takumi code becomes a TakumiError with it as the cause", () => {
  const thrown = Object.assign(new Error('no cache kind is named "x"'), { code: "invalid-input" });
  const error = codedError(thrown);

  expect(isTakumiError(error) && error.code).toBe("invalid-input");
  expect(isTakumiError(error) && error.cause).toBe(thrown);
});

test("an error without a takumi code passes through", () => {
  const abort = new DOMException("aborted", "AbortError");
  const napi = Object.assign(new Error("failed"), { code: "GenericFailure" });

  expect(codedError(abort)).toBe(abort);
  expect(codedError(napi)).toBe(napi);
});
