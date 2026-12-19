import { expect, spyOn, test } from "bun:test";
import { Renderer } from "../src/export";

const renderer = new Renderer();

/** The messages rendering a box styled with `style` logs. */
async function warningsOf(style: string, options: { format?: "raw" } = {}) {
  const warn = spyOn(console, "warn").mockImplementation(() => {});

  try {
    const image = await renderer.render(
      { tagName: "div", style },
      { width: 4, height: 4, ...options },
    );
    // A warning logged on a worker thread prints on the JS thread's next turn.
    await new Promise((resolve) => setImmediate(resolve));

    return { image, messages: warn.mock.calls.map(([message]) => String(message)) };
  } finally {
    warn.mockRestore();
  }
}

test("warns about a property takumi does not support, with its place", async () => {
  const { messages } = await warningsOf("color: red; widht: 1px");

  expect(messages).toEqual([
    expect.stringMatching(
      /^takumi: ignored the property `widht` at line 1, column \d+ of its style sheet or `style` attribute, since takumi does not support it\. Check its spelling\.$/,
    ),
  ]);
});

test("an invalid value drops only its declaration", async () => {
  const { image, messages } = await warningsOf(
    "width: 4px; height: -1.5%; padding: 4px; background-color: rgb(255, 0, 0)",
    { format: "raw" },
  );

  expect(Array.from(image.subarray(0, 4))).toEqual([255, 0, 0, 255]);
  expect(messages).toEqual([
    "takumi: ignoring invalid value `height: -1.5%` at line 1, column 13 of its `style` attribute",
  ]);
});

test.each([
  "justify-content: star",
  "color: notacolor",
  "width: invalid",
  "align-items: invalid",
  "border-radius: invalid",
  "border-radius: 10px / invalid",
  "padding: invalid",
  "gap: invalid",
  "text-decoration-line: invalid",
])("warns about the invalid value in `%s`", async (declaration) => {
  const { messages } = await warningsOf(declaration);

  expect(messages).toEqual([
    `takumi: ignoring invalid value \`${declaration}\` at line 1, column 1 of its \`style\` attribute`,
  ]);
});
