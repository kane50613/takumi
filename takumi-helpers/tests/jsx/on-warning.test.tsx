import { expect, spyOn, test } from "bun:test";
import { fromJsx } from "../../src/jsx";
import type { TakumiWarning } from "../../src";

test("JSX conversion reports to its caller before rejecting an invalid SVG style", async () => {
  const printed = spyOn(console, "warn").mockImplementation(() => {});
  const read = async (color: string) => {
    const warnings: TakumiWarning[] = [];
    await expect(
      fromJsx(
        <svg>
          <g style={{ fill: color }} />
        </svg>,
        {
          onWarning(warning) {
            warnings.push(warning);
            throw new Error("receiver failed");
          },
        },
      ),
    ).rejects.toThrow("Invalid SVG style value");
    expect(warnings).toEqual([{ code: "invalid-css", message: expect.stringContaining(color) }]);
  };
  try {
    await Promise.all([read("red;stroke:blue"), read("green;stroke:yellow")]);
    expect(printed).not.toHaveBeenCalled();
  } finally {
    printed.mockRestore();
  }
});
