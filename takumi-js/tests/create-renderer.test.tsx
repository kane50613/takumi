import { expect, test } from "bun:test";
import { createRenderer, render } from "../src";

const mono = await Bun.file("../assets/fonts/geist/GeistMono[wght].woff2").arrayBuffer();
const options = { width: 120, height: 40, onWarning: () => {} };
const text = <div style={{ fontFamily: "Mono", fontSize: 24 }}>Mono</div>;

test("draws with the fonts it was created with", async () => {
  const renderer = createRenderer({ fonts: [{ name: "Mono", data: mono }] });

  expect(await renderer.render(text, options)).toEqual(
    await render(text, { ...options, fonts: [{ name: "Mono", data: mono }] }),
  );
  renderer.dispose();
});

test("keeps a cache of its own", async () => {
  const renderer = createRenderer();

  await renderer.render(text, options);

  expect(renderer.cache.stats().glyphs.current).toBeGreaterThan(0);
  renderer.cache.clear("glyphs");
  expect(renderer.cache.stats().glyphs.current).toBe(0);
  renderer.dispose();
});

test("renders SVG with format svg", async () => {
  using renderer = createRenderer();

  expect(await renderer.render(text, { ...options, format: "svg" })).toStartWith("<svg");
});

test("rejects a render once disposed", async () => {
  const renderer = createRenderer();

  renderer.dispose();

  await expect(renderer.render(text, options)).rejects.toThrow("disposed");
});

test("rejects a render disposed while the renderer starts, and keeps nothing", async () => {
  const renderer = createRenderer({ fonts: [{ name: "Mono", data: mono }] });
  const rendering = renderer.render(text, options);

  renderer.dispose();

  await expect(rendering).rejects.toThrow("disposed");
});

test("starts again after a font it was created with fails to load", async () => {
  let fail = true;
  const renderer = createRenderer({
    fonts: [
      {
        name: "Mono",
        data: () => {
          if (fail) {
            fail = false;

            throw new Error("offline");
          }

          return mono;
        },
      },
    ],
  });

  await expect(renderer.render(text, options)).rejects.toThrow("offline");
  expect(await renderer.render(text, options)).toBeInstanceOf(Uint8Array);
  renderer.dispose();
});

test("sends the warnings of JSX conversion to onWarning", async () => {
  const codes: string[] = [];

  await render(<div style={{ color: "red;background:blue" }}>x</div>, {
    ...options,
    onWarning: (warning) => codes.push(warning.code),
  });

  expect(codes).toContain("invalid-css");
});

test("goes on when onWarning throws", async () => {
  const seen: string[] = [];

  expect(
    await render(<div>中</div>, {
      ...options,
      onWarning: (warning) => {
        seen.push(warning.code);

        throw new Error("handler failed");
      },
    }),
  ).toBeInstanceOf(Uint8Array);
  expect(seen).toEqual(["missing-glyph"]);
});

test("frees the renderers cache.configure replaced when disposed", async () => {
  const freed: string[] = [];
  const renderer = createRenderer();

  await renderer.render(text, options);
  renderer.cache.configure({ maxBytes: 1024 * 1024 });
  await renderer.render(text, options);

  const { Renderer: Native } = await import("@takumi-rs/core");
  const free = (label: string) => () => freed.push(label);

  // The native renderer has nothing to free, so give both a `free` to count the calls.
  Object.defineProperty(Native.prototype, "free", { value: free("freed"), configurable: true });

  renderer.dispose();
  Reflect.deleteProperty(Native.prototype, "free");

  expect(freed).toEqual(["freed", "freed"]);
});

test("passes jsx.onWarning the conversion's warnings without a top-level onWarning", async () => {
  const codes: string[] = [];

  await render(<div style={{ color: "red;background:blue" }}>x</div>, {
    width: 20,
    height: 20,
    jsx: { onWarning: (warning) => codes.push(warning.code) },
  });

  expect(codes).toContain("invalid-css");
});
