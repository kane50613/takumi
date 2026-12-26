import { expect, spyOn, test } from "bun:test";
import { Renderer } from "../bundlers/node";

test("warns about an unsupported property in each style sheet that uses it", async () => {
  const warn = spyOn(console, "warn").mockImplementation(() => {});
  const renderer = new Renderer();
  const options = { width: 4, height: 4, format: "raw" } as const;

  try {
    await renderer.render("<div></div>", { ...options, css: ["div { takumi-test-property: 1 }"] });
    await renderer.render("<div></div>", {
      ...options,
      css: ["div {\n  color: red;\n  takumi-test-property: 2;\n}"],
    });

    const warnings = warn.mock.calls
      .map(([message]) => String(message))
      .filter((message) => message.includes("takumi-test-property"));

    expect(warnings).toEqual([
      "takumi: ignored the property `takumi-test-property` at line 1, column 28 of its style sheet or `style` attribute, since takumi does not support it. Check its spelling.",
      "takumi: ignored the property `takumi-test-property` at line 3, column 24 of its style sheet or `style` attribute, since takumi does not support it. Check its spelling.",
    ]);
  } finally {
    warn.mockRestore();
    renderer.free();
  }
});

test("warns about a style object value only where nothing stands in for it", async () => {
  const warn = spyOn(console, "warn").mockImplementation(() => {});
  const renderer = new Renderer();
  const style = {
    display: "flexx",
    background: "red",
    backgroundImage: "paint(dots)",
    width: "-moz-fit-content",
    color: "",
    opacity: false,
  };

  try {
    // @ts-expect-error: invalid type test
    await renderer.render({ type: "container", style }, { width: 4, height: 4, format: "raw" });

    const warnings = warn.mock.calls.map(([message]) => String(message));

    expect(warnings).toHaveLength(1);
    expect(warnings[0]).toStartWith("takumi: ignoring invalid value for display");
  } finally {
    warn.mockRestore();
    renderer.free();
  }
});
