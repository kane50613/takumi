import { testWarnings } from "../../takumi-bindings-js/tests/on-warning";
import { expect, test } from "bun:test";
import { render, type TakumiWarning } from "../src";
import { ImageResponse } from "../src/response";

const size = { width: 24, height: 24 };

testWarnings((source, options) => render(source, { ...size, ...options }));
testWarnings(
  (source, options) => new ImageResponse(source, { ...size, ...options }).ready,
  "response",
);

test("option warnings belong to each render", async () => {
  const options = { ...size, widht: 24, stylesheets: [] };
  for (let i = 0; i < 2; i++) {
    const warnings: TakumiWarning[] = [];
    await render(<div />, { ...options, onWarning: (warning) => warnings.push(warning) });
    expect(warnings).toEqual([
      { code: "unknown-option", message: expect.stringContaining("Did you mean `width`?") },
      { code: "deprecated-option", message: expect.stringContaining("stylesheets") },
    ]);
  }
});

test("font and image failures reach the same callback as JSX styles", async () => {
  const warnings: TakumiWarning[] = [];
  await render(
    <div style={{ color: "notacolor" }}>
      <img src="https://example.com/absent.png" />
    </div>,
    {
      ...size,
      images: { fetch: async () => new Response(null, { status: 404 }), throwOnError: false },
      fonts: [{ name: "Broken", optional: true, data: new Uint8Array([1, 2]) }],
      onWarning: (warning) => warnings.push(warning),
    },
  );
  expect(warnings).toContainEqual({
    code: "font-load-failed",
    message: expect.stringContaining("Failed to load the font"),
  });
  expect(warnings).toContainEqual({
    code: "image-load-failed",
    message: expect.stringContaining("absent.png"),
  });
  expect(warnings).toContainEqual({
    code: "invalid-css",
    message: expect.stringContaining("notacolor"),
  });
});

test("the JSX warning precedes the original conversion error", async () => {
  const warnings: TakumiWarning[] = [];
  await expect(
    render(<svg style={{ fill: "red; stroke: blue" }} />, {
      ...size,
      onWarning: (warning) => warnings.push(warning),
    }),
  ).rejects.toThrow("Invalid SVG style value");
  expect(warnings).toEqual([
    { code: "invalid-css", message: expect.stringContaining("red; stroke") },
  ]);
});
