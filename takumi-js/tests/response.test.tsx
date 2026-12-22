import { describe, expect, mock, spyOn, test } from "bun:test";
import { Renderer as NativeRenderer } from "@takumi-rs/core";
import ImageResponse from "../src/response";
import { type Fallback, type FallbackAsset, Renderer } from "../src";

describe("ImageResponse", () => {
  test("should accept an element tree in render()", async () => {
    const node = { tagName: "div", children: ["Hello from node"] };
    const call = spyOn(NativeRenderer.prototype, "render");

    const output = await new Renderer().render(node, { width: 8, height: 8 });

    expect(output).toBeInstanceOf(Uint8Array);
    expect(call.mock.calls[0]?.[0]).toEqual(node);
    call.mockRestore();
  });

  test("rejects without invoking the renderer when the signal is already aborted", async () => {
    const node = { tagName: "div", children: ["x"] };
    const call = spyOn(NativeRenderer.prototype, "render");
    const controller = new AbortController();
    controller.abort();

    await expect(
      new Renderer().render(node, { width: 8, height: 8, signal: controller.signal }),
    ).rejects.toThrow();
    expect(call).not.toHaveBeenCalled();
    call.mockRestore();
  });

  test("should not crash", async () => {
    const response = new ImageResponse(<div>Hello</div>);

    expect(response.status).toBe(200);
    expect(response.headers.get("content-type")).toBe("image/png");

    expect(await response.arrayBuffer()).toBeDefined();
  });

  test.each([true, false, undefined])(
    "streams only image bytes with report set to %s",
    async (report) => {
      const onWarning = mock(() => {});
      const html = '<div style="width:1px;height:1px;background:red;unknown:1"></div>';
      const response = new ImageResponse(html, {
        width: 1,
        height: 1,
        onWarning,
        ...(report === undefined ? {} : { report }),
        format: "raw",
      });

      await response.ready;

      expect(new Uint8Array(await response.arrayBuffer())).toEqual(
        new Uint8Array([255, 0, 0, 255]),
      );
      expect(onWarning).toHaveBeenCalledTimes(1);
      expect(response.warnings.map((warning) => warning.code)).toEqual(
        report ? ["unsupported-css"] : [],
      );
    },
  );

  test("draws on the renderer passed as renderer", async () => {
    const mono = await Bun.file("../assets/fonts/geist/GeistMono[wght].woff2").arrayBuffer();
    const node = <div style={{ fontFamily: "Mono", fontSize: 24 }}>Mono</div>;
    const options = { width: 120, height: 40 };

    using renderer = new Renderer({ fonts: [{ name: "Mono", data: mono }] });
    const response = new ImageResponse(node, { ...options, renderer });

    expect(new Uint8Array(await response.arrayBuffer())).toEqual(
      new Uint8Array(await renderer.render(node, options)),
    );
    expect(renderer.cache.stats().glyphs.current).toBeGreaterThan(0);
  });

  test("includes conversion and rendering warnings once each", async () => {
    const codes: string[] = [];
    const response = new ImageResponse(
      <div style={{ color: "red;background:blue", background: "red" }}>中</div>,
      {
        width: 1,
        height: 1,
        format: "raw",
        report: true,
        onWarning: (warning) => codes.push(warning.code),
      },
    );

    await response.ready;

    expect(new Uint8Array(await response.arrayBuffer())).toEqual(new Uint8Array([255, 0, 0, 255]));
    expect(codes).toEqual(["invalid-css", "missing-glyph"]);
    expect(response.warnings.map(({ code }) => code)).toEqual(codes);
  });

  test("prints what the render could not draw, and resolves ready", async () => {
    const warn = spyOn(console, "warn").mockImplementation(() => {});
    const response = new ImageResponse(<div style={{ fontFamily: "Missing" }}>Hello 中</div>, {
      width: 100,
      height: 100,
    });

    await response.arrayBuffer();

    const warnings = warn.mock.calls.map(([message]) => String(message));

    warn.mockRestore();

    expect(await response.ready).toBeUndefined();
    expect(warnings).toEqual([
      expect.stringContaining('takumi: No font draws "中".'),
      expect.stringContaining('takumi: No font provides the family "Missing".'),
    ]);
  });

  test("loads the fonts loadFallbacks returns", async () => {
    const cjk = await Bun.file(
      "../assets/fonts/noto-sans/NotoSansTC-VariableFont_wght.woff2",
    ).arrayBuffer();
    const loadFallbacks = mock((_fallbacks: Fallback[]): FallbackAsset[] => [
      { type: "font", font: { name: "Noto Sans TC", data: cjk } },
    ]);
    const warn = spyOn(console, "warn").mockImplementation(() => {});
    const response = new ImageResponse(<div>Hello 中</div>, {
      width: 100,
      height: 100,
      loadFallbacks,
    });

    await response.arrayBuffer();

    const warnings = warn.mock.calls;

    warn.mockRestore();

    expect(loadFallbacks.mock.calls).toEqual([[[{ type: "text", grapheme: "中" }]]]);
    expect(warnings).toEqual([]);
  });

  test("should set content-type", async () => {
    const response = new ImageResponse(<div>Hello</div>, {
      width: 100,
      height: 100,
      format: "png",
    });

    expect(response.headers.get("content-type")).toBe("image/png");
    expect(await response.arrayBuffer()).toBeDefined();
  });

  test("should set ico content-type", async () => {
    const response = new ImageResponse(<div>Hello</div>, {
      width: 128,
      height: 128,
      format: "ico",
    });

    expect(response.headers.get("content-type")).toBe("image/x-icon");
    expect(await response.arrayBuffer()).toBeDefined();
  });

  test("should resolve concurrent requests via Promise.all without hanging", async () => {
    const promises = Array.from({ length: 100 }).map(async (_, i) => {
      const response = new ImageResponse(<div>Concurrent {i}</div>);
      const buffer = await response.arrayBuffer();
      return buffer;
    });

    const buffers = await Promise.all(promises);
    expect(buffers).toHaveLength(100);
    for (const buffer of buffers) {
      expect(buffer).toBeDefined();
    }
  });

  test("should expose rendering errors through ready promise and call onError", async () => {
    const error = new Error("primary render failed");
    const call = spyOn(NativeRenderer.prototype, "render").mockRejectedValue(error);
    const onError = mock();

    const response = new ImageResponse(<div>Hello</div>, { onError });

    const readyResult = response.ready.catch((caughtError) => caughtError);
    const bodyResult = response.arrayBuffer().catch((caughtError) => caughtError);

    expect(await readyResult).toBe(error);
    expect(await bodyResult).toBe(error);
    expect(onError).toHaveBeenCalledTimes(1);
    expect(onError.mock.calls[0]?.[0]).toBe(error);
    call.mockRestore();
  });

  test("does not emit an unhandledRejection when ready is never awaited", async () => {
    const error = new Error("font load failed");

    const rejections: unknown[] = [];
    const handler = (reason: unknown) => {
      rejections.push(reason);
    };
    process.on("unhandledRejection", handler);

    try {
      const response = new ImageResponse(<div>Hello</div>, {
        fonts: [{ key: "failing-font", data: () => Promise.reject(error) }],
        onError() {},
      });
      await response.arrayBuffer().catch(() => {});
      await Bun.sleep(50);

      expect(rejections).toHaveLength(0);
      await expect(response.ready).rejects.toThrow();
    } finally {
      process.off("unhandledRejection", handler);
    }
  });

  test("should not crash on social template with pre-wrap and emoji", async () => {
    const posts = [
      {
        user: "Sarah Jenkins",
        handle: "@sjenkins",
        time: "2h",
        content:
          "Just deployed our new rendering pipeline! The performance gains are absolutely incredible. Seeing a 40% reduction in TTFB across all endpoints.",
        likes: "1.2K",
        comments: "34",
        showIcons: true,
      },
      {
        user: "Mike Chen",
        handle: "@mike_codes",
        time: "4h",
        content:
          "Is anyone else obsessed with how clean the Satori APIs are? Moving our open graph image generation to Edge has been a game changer for our latency.",
        likes: "856",
        comments: "12",
        showIcons: false,
      },
      {
        user: "Design Daily",
        handle: "@designdaily",
        time: "7h",
        content:
          "Remember to check your contrast ratios! Accessibility isn't an afterthought, it's a fundamental part of good software design.",
        likes: "4.5K",
        comments: "128",
        showIcons: false,
      },
    ] as const;

    const response = new ImageResponse(
      <div
        style={{
          display: "flex",
          flexDirection: "column",
          width: "100%",
          height: "100%",
          backgroundColor: "#15202b",
          padding: "40px",
          fontFamily: "'Geist', sans-serif",
        }}
      >
        <div
          style={{
            display: "flex",
            flexDirection: "column",
            gap: "24px",
            flex: 1,
          }}
        >
          {posts.map((post, i) => (
            <div
              key={post.user}
              style={{
                display: "flex",
                flexDirection: "column",
                backgroundColor: "#192734",
                borderRadius: "16px",
                padding: "24px",
                border: "1px solid #38444d",
              }}
            >
              <div
                style={{
                  display: "flex",
                  alignItems: "center",
                  marginBottom: "16px",
                }}
              >
                <div
                  style={{
                    width: "56px",
                    height: "56px",
                    borderRadius: "28px",
                    backgroundColor: `hsl(${i * 60 + 200}, 70%, 50%)`,
                    marginRight: "16px",
                  }}
                />
                <div style={{ display: "flex", flexDirection: "column" }}>
                  <span
                    style={{
                      fontSize: "20px",
                      fontWeight: 700,
                      color: "#ffffff",
                    }}
                  >
                    {post.user}
                  </span>
                  <span style={{ fontSize: "18px", color: "#8899a6" }}>
                    {post.handle} · {post.time}
                  </span>
                </div>
              </div>

              <span
                style={{
                  fontSize: "22px",
                  color: "#ffffff",
                  lineHeight: "1.5",
                  marginBottom: "20px",
                  whiteSpace: "pre-wrap",
                }}
              >
                {post.content}
                {post.showIcons && " 🚀🔥"}
              </span>

              <div style={{ display: "flex", gap: 24, color: "#8899a6" }}>
                <div style={{ display: "flex", alignItems: "center", gap: "8px" }}>
                  💬<span style={{ fontSize: "18px" }}>{post.comments}</span>
                </div>
                <div style={{ display: "flex", alignItems: "center", gap: "8px" }}>
                  🔁
                  <span style={{ fontSize: "18px" }}>
                    {Math.floor(Number.parseInt(post.likes, 10) / 4)}
                  </span>
                </div>
                <div style={{ display: "flex", alignItems: "center", gap: "8px" }}>
                  ❤️
                  <span style={{ fontSize: "18px" }}>{post.likes}</span>
                </div>
              </div>
            </div>
          ))}
        </div>
      </div>,
      {
        width: 1200,
        height: 630,
        emoji: "twemoji",
      },
    );

    await expect(response.arrayBuffer()).resolves.toBeDefined();
  });
});
