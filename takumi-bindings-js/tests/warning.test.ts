import { expect, spyOn, test } from "bun:test";
import { prepareSource, renderPrepared, type TakumiWarning } from "../src";
import { fontBackend } from "./font-backend";

test("a prepared document never retains its caller's receiver", async () => {
  const printed = spyOn(console, "warn").mockImplementation(() => {});
  const read: TakumiWarning[] = [];
  const drawn: TakumiWarning[] = [];
  const { fonts } = fontBackend();
  try {
    const prepared = await prepareSource(
      fonts,
      "a",
      {},
      { onWarning: (warning) => read.push(warning) },
      (request) => {
        request.reportWarning?.("unsupported-css", "read");
        request.reportWarning?.("unresolved-font-family", "Pending");
        return { images: [], fonts: [], missingCharacters: ["中"] };
      },
    );
    await renderPrepared(
      fonts,
      prepared,
      { onWarning: (warning) => drawn.push(warning) },
      (_, options) => {
        options.reportWarning?.("unsupported-css", "draw");
        options.reportWarning?.("unresolved-font-family", "Missing");
      },
    );
    expect(read).toEqual([
      { code: "unsupported-css", message: "read" },
      { code: "missing-glyph", message: expect.stringContaining("中") },
    ]);
    expect(drawn).toEqual([
      { code: "unsupported-css", message: "draw" },
      {
        code: "unresolved-font-family",
        message: expect.stringContaining('No font provides the family "Missing"'),
      },
    ]);
    expect(printed).not.toHaveBeenCalled();
  } finally {
    printed.mockRestore();
  }
});
