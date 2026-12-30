import { describe, expect, mock, spyOn, test } from "bun:test";
import ImageResponse from "../src/response";
import { render } from "../src";
import type { Node } from "@takumi-rs/helpers";

describe("ImageResponse", () => {
  test("should accept Takumi Node input in render()", async () => {
    const node: Node = {
      type: "container",
      children: [{ type: "text", text: "Hello from node" }],
    };
    const mockedImage = new Uint8Array([1, 2, 3]);
    const prepared = {};
    const renderer = {
      prepare: mock(async (inputNode) => {
        expect(inputNode).toEqual(node);
        return prepared;
      }),
      render: mock(async (inputPrepared) => {
        expect(inputPrepared).toBe(prepared);
        return mockedImage;
      }),
    } as any;

    const output = await render(node, { renderer });

    expect(output).toEqual(mockedImage);
    expect(renderer.render).toHaveBeenCalledTimes(1);
  });

  test("rejects without invoking the renderer when the signal is already aborted", async () => {
    const node: Node = { type: "container", children: [{ type: "text", text: "x" }] };
    const renderer = { render: mock(async () => new Uint8Array()) } as any;
    const controller = new AbortController();
    controller.abort();

    await expect(render(node, { renderer, signal: controller.signal })).rejects.toThrow();
    expect(renderer.render).not.toHaveBeenCalled();
  });

  test("should not crash", async () => {
    const response = new ImageResponse(<div>Hello</div>);

    expect(response.status).toBe(200);
    expect(response.headers.get("content-type")).toBe("image/png");

    expect(await response.arrayBuffer()).toBeDefined();
  });

  test("stops the render when the body is cancelled, without reporting an error", async () => {
    let signal: AbortSignal | undefined;
    const renderer = {
      prepare: mock(async () => ({})),
      render: mock((_prepared: unknown, options: { signal: AbortSignal }) => {
        signal = options.signal;

        return new Promise((_, reject) => {
          options.signal.addEventListener("abort", () => reject(options.signal.reason));
        });
      }),
    } as any;
    const onError = mock(() => {});
    const response = new ImageResponse(<div>Hello</div>, { renderer, onError });

    while (!signal) {
      await Bun.sleep(1);
    }

    const left = new Error("The client left");

    await response.body?.cancel(left);

    await expect(response.ready).rejects.toBe(left);
    expect(signal.aborted).toBe(true);
    expect(onError).not.toHaveBeenCalled();
  });

  test("reports an abort of the given signal that a cancel follows", async () => {
    const onError = mock(() => {});
    const controller = new AbortController();
    const response = new ImageResponse(<div>Hello</div>, { signal: controller.signal, onError });

    controller.abort(new Error("Too slow"));
    await response.body?.cancel();

    await expect(response.ready).rejects.toThrow("Too slow");
    expect(onError).toHaveBeenCalledTimes(1);
  });

  test("still reports an error when the given signal aborts", async () => {
    const onError = mock(() => {});
    const response = new ImageResponse(<div>Hello</div>, {
      signal: AbortSignal.abort(new Error("Too slow")),
      onError,
    });

    await expect(response.ready).rejects.toThrow("Too slow");
    expect(onError).toHaveBeenCalledTimes(1);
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

  test("loads the fonts loadFallbackFonts returns", async () => {
    const cjk = await Bun.file(
      "../assets/fonts/noto-sans/NotoSansTC-VariableFont_wght.woff2",
    ).arrayBuffer();
    const loadFallbackFonts = mock((_characters: string[]) => [
      { name: "Noto Sans TC", data: cjk },
    ]);
    const warn = spyOn(console, "warn").mockImplementation(() => {});
    const response = new ImageResponse(<div>Hello 中</div>, {
      width: 100,
      height: 100,
      loadFallbackFonts,
    });

    await response.arrayBuffer();

    const warnings = warn.mock.calls;

    warn.mockRestore();

    expect(loadFallbackFonts.mock.calls).toEqual([[["中"]]]);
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
    const renderer = {
      prepare: mock(async () => ({})),
      render: mock(async () => {
        throw error;
      }),
    } as any;

    const onError = mock();

    const response = new ImageResponse(<div>Hello</div>, {
      renderer,
      onError,
    });

    const readyResult = response.ready.catch((caughtError) => caughtError);
    const bodyResult = response.arrayBuffer().catch((caughtError) => caughtError);

    expect(await readyResult).toBe(error);
    expect(await bodyResult).toBe(error);
    expect(onError).toHaveBeenCalledTimes(1);
    expect(onError.mock.calls[0]?.[0]).toBe(error);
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

test("sets nosniff on raw responses unless the caller provides the header", async () => {
  const raw = new ImageResponse(<div />, { format: "raw", width: 2, height: 2 });
  const custom = new ImageResponse(<div />, {
    format: "raw",
    width: 2,
    height: 2,
    headers: { "X-Content-Type-Options": "custom" },
  });

  await Promise.all([raw.arrayBuffer(), custom.arrayBuffer()]);
  expect(raw.headers.get("x-content-type-options")).toBe("nosniff");
  expect(custom.headers.get("x-content-type-options")).toBe("custom");
});
