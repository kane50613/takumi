import { expect, mock, test } from "bun:test";
import { runInNewContext } from "node:vm";
import { Renderer, render } from "../src";

const mono = await Bun.file("../assets/fonts/geist/GeistMono[wght].woff2").arrayBuffer();
const options = { width: 120, height: 40, onWarning: () => {} };
const text = <div style={{ fontFamily: "Mono", fontSize: 24 }}>Mono</div>;

test("draws with the fonts it was built with", async () => {
  const renderer = new Renderer({ fonts: [{ name: "Mono", data: mono }] });

  expect(await renderer.render(text, options)).toEqual(
    await render(text, { ...options, fonts: [{ name: "Mono", data: mono }] }),
  );
  renderer.dispose();
});

test("keeps constructor font order when the second face loads first", async () => {
  const alternate = await Bun.file(
    "../assets/fonts/geist/geist-latin-wght-300-800.ttf",
  ).arrayBuffer();
  const started = Promise.withResolvers<void>();
  const slow = Promise.withResolvers<ArrayBuffer>();
  using renderer = new Renderer({
    fonts: [
      { name: "Mono", key: "first", data: () => slow.promise },
      {
        name: "Mono",
        key: "second",
        data: () => {
          started.resolve();

          return alternate;
        },
      },
    ],
  });
  const actual = renderer.render(
    <div style={{ fontFamily: "Mono", fontSize: 24, background: "white" }}>Mono</div>,
    { ...options, format: "raw" },
  );

  await started.promise;

  const data = await Bun.file("tests/fixtures/font-order.png").arrayBuffer();
  const expected = await render(<img src="font-order.png" width={120} height={40} />, {
    ...options,
    format: "raw",
    images: [{ src: "font-order.png", data }],
  });

  slow.resolve(mono);
  expect(await actual).toEqual(expected);
});

test("loads the first face for a repeated constructor key once across concurrent renders", async () => {
  const first = mock(async () => mono);
  const second = mock(() => mono);
  using renderer = new Renderer({
    fonts: [
      { name: "Mono", key: "body", data: first },
      { name: "Mono", key: "body", data: second },
    ],
  });

  await Promise.all([renderer.render(text, options), renderer.measure(text, options)]);

  expect(first).toHaveBeenCalledTimes(1);
  expect(second).not.toHaveBeenCalled();
});

test("keeps a cache of its own", async () => {
  const renderer = new Renderer();

  await renderer.render(text, options);

  expect(renderer.cache.stats().glyphs.current).toBeGreaterThan(0);
  renderer.cache.clear("glyphs");
  expect(renderer.cache.stats().glyphs.current).toBe(0);
  renderer.dispose();
});

test("renders SVG with format svg", async () => {
  using renderer = new Renderer();

  expect(await renderer.render(text, { ...options, format: "svg" })).toStartWith("<svg");
});

test("rejects a render once disposed", async () => {
  const renderer = new Renderer();

  renderer.dispose();

  await expect(renderer.render(text, options)).rejects.toThrow("disposed");
});

test("rejects a render disposed while the renderer starts, and keeps nothing", async () => {
  const renderer = new Renderer({ fonts: [{ name: "Mono", data: mono }] });
  const rendering = renderer.render(text, options);

  renderer.dispose();

  await expect(rendering).rejects.toThrow("disposed");
});

test("starts again after a font it was built with fails to load", async () => {
  let fail = true;
  const renderer = new Renderer({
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

test("frees a renderer cache.configure replaced once no render uses it", async () => {
  const { Renderer: Native } = await import("@takumi-rs/core");
  let freed = 0;

  // The native renderer has nothing to free, so give it a `free` that counts the calls.
  Object.defineProperty(Native.prototype, "free", {
    value: () => {
      freed++;
    },
    configurable: true,
  });

  try {
    const renderer = new Renderer();

    await renderer.render(text, options);
    renderer.cache.configure({ maxBytes: 1024 * 1024 });
    expect(freed).toBe(1);

    // Holds the next render inside its renderer, so `configure` retires a renderer in use.
    const original: unknown = Reflect.get(Native.prototype, "render");
    const entered = Promise.withResolvers<void>();
    const gate = Promise.withResolvers<void>();

    Object.defineProperty(Native.prototype, "render", {
      configurable: true,
      writable: true,
      value: async function (this: unknown, ...args: unknown[]) {
        Object.defineProperty(Native.prototype, "render", {
          configurable: true,
          writable: true,
          value: original,
        });
        entered.resolve();
        await gate.promise;

        return typeof original === "function" ? Reflect.apply(original, this, args) : undefined;
      },
    });

    const running = renderer.render(text, options);

    await entered.promise;
    renderer.cache.configure({ maxBytes: 2 * 1024 * 1024 });
    expect(freed).toBe(1);
    gate.resolve();
    await running;
    expect(freed).toBe(2);

    renderer.dispose();
    expect(freed).toBe(2);
  } finally {
    Reflect.deleteProperty(Native.prototype, "free");
  }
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

test("rejects a render after dispose without waiting for its input", async () => {
  const renderer = new Renderer();
  const never = new Promise<never>(() => {});

  renderer.dispose();

  await expect(renderer.render(never, options)).rejects.toThrow("disposed");
  await expect(renderer.measure(never, options)).rejects.toThrow("disposed");
  await expect(
    renderer.renderAnimation([{ node: never, duration: 100 }], {
      ...options,
      format: "webp",
      fps: 10,
    }),
  ).rejects.toThrow("disposed");
});

test("loads nothing until the first render", async () => {
  const data = mock(() => mono);
  using renderer = new Renderer({ fonts: [{ name: "Mono", data }] });

  expect(data).not.toHaveBeenCalled();
  await renderer.render(text, options);
  expect(data).toHaveBeenCalledTimes(1);
});

test("keeps its methods bound when destructured", async () => {
  using renderer = new Renderer();
  const { render: renderOwn, measure } = renderer;

  expect(await renderOwn(text, options)).toBeInstanceOf(Uint8Array);
  expect((await measure(text, options)).width).toBeGreaterThan(0);
});

test("registerFont keeps a font across cache.configure and for paint trees", async () => {
  const font = { name: "Mono", data: mono };
  const styled = <div style={{ fontFamily: "Mono", fontSize: 24 }}>Mono</div>;
  const size = { width: 120, height: 40 };
  using reference = new Renderer({ fonts: [font] });
  using renderer = new Renderer();

  await renderer.paint(styled, size);
  await renderer.registerFont(font);

  const image = await renderer.render(styled, size);
  const tree = await renderer.paint(styled, size);

  renderer.cache.configure({ maxBytes: 1024 * 1024 });

  expect(image).toEqual(await reference.render(styled, size));
  expect(await renderer.render(styled, size)).toEqual(image);
  expect(JSON.stringify(tree)).toBe(JSON.stringify(await reference.paint(styled, size)));
});

test("a font registerFont fails to load leaves the renderer working", async () => {
  using renderer = new Renderer();
  const gone = { name: "Gone", data: () => Promise.reject(new Error("gone")) };

  await expect(renderer.registerFont(gone)).rejects.toThrow("gone");
  expect(await renderer.render(<div>a</div>, { width: 8, height: 8 })).toBeInstanceOf(Uint8Array);
});

test("a font registerFont fails to load for paint trees stays out of later renderers", async () => {
  const size = { width: 8, height: 8 };
  const load = mock(() => Promise.reject<ArrayBuffer>(new Error("gone")));
  using renderer = new Renderer();

  load.mockResolvedValueOnce(mono);
  await renderer.paint(<div>a</div>, size);
  await expect(renderer.registerFont({ name: "Mono", data: load })).rejects.toThrow("gone");

  renderer.cache.configure({ maxBytes: 1024 * 1024 });
  expect(await renderer.render(<div>a</div>, size)).toBeInstanceOf(Uint8Array);
  expect(load).toHaveBeenCalledTimes(2);
});

test("a font registerFont fails to load again stays out of later paint trees", async () => {
  const size = { width: 8, height: 8 };
  const load = mock(() => Promise.reject<ArrayBuffer>(new Error("gone")));
  using renderer = new Renderer();

  load.mockResolvedValueOnce(mono);
  load.mockImplementationOnce(async () => {
    renderer.cache.configure({ maxBytes: 1024 * 1024 });
    await renderer.render(<div>a</div>, size);

    return mono;
  });
  await renderer.paint(<div>a</div>, size);
  await expect(renderer.registerFont({ name: "Mono", data: load })).rejects.toThrow("gone");

  renderer.cache.configure({ maxBytes: 1024 * 1024 });
  await renderer.paint(<div>a</div>, size);
  expect(load).toHaveBeenCalledTimes(3);
});

test("registerFont reaches the renderers that start while the font loads", async () => {
  const styled = <div style={{ fontFamily: "Mono", fontSize: 24 }}>Mono</div>;
  const size = { width: 120, height: 40 };
  const started = Promise.withResolvers<void>();
  const slow = Promise.withResolvers<ArrayBuffer>();
  using reference = new Renderer({ fonts: [{ name: "Mono", data: mono }] });
  using renderer = new Renderer();

  const registered = renderer.registerFont({
    name: "Mono",
    data: () => {
      started.resolve();

      return slow.promise;
    },
  });

  await started.promise;
  renderer.cache.configure({ maxBytes: 1024 * 1024 });
  await renderer.render(styled, size);
  await renderer.paint(styled, size);
  slow.resolve(mono);
  await registered;

  expect(await renderer.render(styled, size)).toEqual(await reference.render(styled, size));
  expect(JSON.stringify(await renderer.paint(styled, size))).toBe(
    JSON.stringify(await reference.paint(styled, size)),
  );
});

test("fonts that fail while a component is pending reject the call alone", async () => {
  using renderer = new Renderer();
  const Slow = async () => {
    await Bun.sleep(20);

    return <div>a</div>;
  };
  const size = { width: 8, height: 8 };
  const unhandled = mock(() => {});

  process.on("unhandledRejection", unhandled);

  try {
    for (const call of [
      (fonts: Promise<never>) => renderer.render(<Slow />, { ...size, fonts }),
      (fonts: Promise<never>) => renderer.measure(<Slow />, { ...size, fonts }),
      (fonts: Promise<never>) => renderer.renderPdf(<Slow />, { fonts }),
      (fonts: Promise<never>) => renderer.measurePdf(<Slow />, { fonts }),
      (fonts: Promise<never>) => renderer.paint(<Slow />, { ...size, fonts }),
    ]) {
      await expect(call(Promise.reject(new Error("gone")))).rejects.toThrow("gone");
      await expect(call(runInNewContext('Promise.reject(new Error("gone"))'))).rejects.toThrow(
        "gone",
      );
    }
  } finally {
    process.off("unhandledRejection", unhandled);
  }

  expect(unhandled).not.toHaveBeenCalled();
});
