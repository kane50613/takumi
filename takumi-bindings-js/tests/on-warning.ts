import { expect, spyOn, test } from "bun:test";
import type { Node } from "@takumi-rs/helpers";
import type { TakumiWarning } from "../src";

type Draw = (
  html: string,
  options: { css: string[]; onWarning?: (warning: TakumiWarning) => void },
) => Promise<unknown>;

export function testWarnings(
  draw: Draw,
  name = "render",
  initialWarnings: TakumiWarning[] = [],
): void {
  test(`${name} ignores an async warning receiver that rejects`, async () => {
    let called = false;
    await draw("<div></div>", {
      css: ["div { takumi-reject: 1 }"],
      async onWarning() {
        called = true;
        throw new Error("receiver rejected");
      },
    });
    await new Promise((resolve) => setImmediate(resolve));
    expect(called).toBe(true);
  });

  test(`${name} keeps concurrent warnings apart even if the receiver throws`, async () => {
    const printed = spyOn(console, "warn").mockImplementation(() => {});
    const drawOne = async (property: string) => {
      const warnings: TakumiWarning[] = [];
      await draw("<div></div>", {
        css: [`div { ${property}: 1; color: invalid-color }`],
        onWarning(warning) {
          warnings.push(warning);
          throw new Error("receiver failed");
        },
      });
      expect(warnings).toEqual([
        ...initialWarnings,
        { code: "unsupported-css", message: expect.stringContaining(property) },
        { code: "invalid-css", message: expect.stringContaining("invalid-color") },
      ]);
    };
    try {
      await Promise.all([drawOne("takumi-left"), drawOne("takumi-right")]);
      await drawOne("takumi-left");
      await new Promise((resolve) => setImmediate(resolve));
      expect(printed).not.toHaveBeenCalled();

      const property = `takumi-console-${name}`;
      await draw("<div></div>", { css: [`div { ${property}: 1; color: invalid-color }`] });
      await new Promise((resolve) => setImmediate(resolve));
      expect(printed).toHaveBeenCalledWith(expect.stringContaining(property));
      printed.mockClear();
      await drawOne(property);
      await new Promise((resolve) => setImmediate(resolve));
      expect(printed).not.toHaveBeenCalled();
    } finally {
      printed.mockRestore();
    }
  });
}

type Options = {
  width: number;
  height: number;
  lang?: string;
  onWarning: (warning: TakumiWarning) => void;
};

export function testRasterWarnings<Source>(renderer: {
  render(source: Node | string, options: Options): Promise<unknown>;
  prepare(source: string, options: Options): Promise<Source>;
  measure(source: Source, options: Pick<Options, "onWarning">): Promise<unknown>;
}): void {
  const size = { width: 24, height: 24 };
  test("a direct render suggests the spelling of an unknown option", async () => {
    const warnings: TakumiWarning[] = [];
    const options = {
      ...size,
      widht: 1,
      onWarning: (warning: TakumiWarning) => warnings.push(warning),
    };
    await renderer.render("<div></div>", options);
    expect(warnings).toEqual([
      { code: "unknown-option", message: expect.stringContaining("Did you mean `width`?") },
    ]);
  });

  test("a failed render delivers earlier warnings before rejecting", async () => {
    const warnings: TakumiWarning[] = [];
    await expect(
      renderer.render('<div style="takumi-failure: 1"></div>', {
        ...size,
        lang: "!",
        onWarning: (warning) => warnings.push(warning),
      }),
    ).rejects.toThrow();
    expect(warnings).toEqual([
      { code: "unsupported-css", message: expect.stringContaining("takumi-failure") },
    ]);
  });

  test("a prepared source reports to the current caller, including on a cache hit", async () => {
    const read: TakumiWarning[] = [];
    const source = await renderer.prepare('<div style="takumi-cached: 1"></div>', {
      ...size,
      onWarning: (warning) => read.push(warning),
    });
    expect(read).toHaveLength(1);
    const drawn: TakumiWarning[] = [];
    await renderer.measure(source, { onWarning: (warning) => drawn.push(warning) });
    expect(drawn).toEqual(read);
    expect(read).toHaveLength(1);
  });

  test("HTML reports an empty image source without a fetch hint", async () => {
    const warnings: TakumiWarning[] = [];
    await renderer.render('<img src="">', {
      ...size,
      onWarning: (warning) => warnings.push(warning),
    });
    expect(warnings).toEqual([
      {
        code: "missing-image",
        message: "left out the image of an <img>, since its `src` is empty.",
      },
    ]);
  });

  test("only a missing image with a name gets the binding hint", async () => {
    const warnings: TakumiWarning[] = [];
    await renderer.render(
      {
        type: "container",
        children: [
          { type: "image", src: "logo" },
          { type: "image", src: "" },
        ],
      },
      {
        ...size,
        onWarning: (warning) => warnings.push(warning),
      },
    );
    expect(warnings).toContainEqual({
      code: "missing-image",
      message: expect.stringContaining("Pass its bytes in `images`"),
    });
    expect(warnings).toContainEqual({
      code: "missing-image",
      message: expect.stringMatching(/is empty\.$/),
    });
  });
}
