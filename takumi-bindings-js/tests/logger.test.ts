import { afterEach, expect, spyOn, test } from "bun:test";
import type * as warning from "../src/warning";
import { emit, logger } from "../src/warning";
import type { LogEntry } from "../src/warning";

afterEach(() => {
  logger.configure({ level: "warn", handler: undefined });
});

test("hands each warning to a handler with its code", () => {
  const entries: LogEntry[] = [];

  logger.configure({ handler: (entry) => entries.push(entry) });
  emit([
    { code: "missing-glyph", message: 'No font draws "中".' },
    {
      code: "image-load-failed",
      message: "Failed to load the image https://images.test/a.png: HTTP 404",
    },
    { code: "unsupported-css", message: "ignored the property `x`" },
  ]);

  expect(entries.map(({ warning }) => warning.code)).toEqual([
    "missing-glyph",
    "image-load-failed",
    "unsupported-css",
  ]);
  expect(entries[1]?.message).toBe("Failed to load the image https://images.test/a.png: HTTP 404");
});

test("prints nothing at the silent level", () => {
  const warn = spyOn(console, "warn").mockImplementation(() => {});

  logger.configure({ level: "silent" });
  emit([{ code: "unsupported-css", message: "x" }]);

  expect(warn).not.toHaveBeenCalled();
  warn.mockRestore();
});

test("puts the console back when the handler is cleared", () => {
  const warn = spyOn(console, "warn").mockImplementation(() => {});

  logger.configure({ handler: () => {} });
  logger.configure({ handler: undefined });
  emit([{ code: "unsupported-css", message: "x" }]);

  expect(warn.mock.calls).toEqual([["takumi: x"]]);
  warn.mockRestore();
});

test("a handler that throws leaves the caller alone", () => {
  logger.configure({
    handler: () => {
      throw new Error("handler failed");
    },
  });

  expect(() => emit([{ code: "unsupported-css", message: "x" }])).not.toThrow();
});

test("one configure reaches every copy of the module", async () => {
  const copy: typeof warning = await import(`../src/warning?copy=${Date.now()}`);
  const entries: LogEntry[] = [];

  logger.configure({ handler: (entry) => entries.push(entry) });
  copy.emit([{ code: "unsupported-css", message: "from another copy" }]);

  expect(entries.map(({ message }) => message)).toEqual(["from another copy"]);
});
