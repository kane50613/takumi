import { describe, expect, it } from "bun:test";
import { Renderer } from "../src/export";

const renderer = new Renderer();

describe("CSS style parsing", () => {
  it("parses a broad set of container layout and visual styles", async () => {
    const result = await renderer.measure(
      {
        tagName: "div",
        style: [
          "width: 320px",
          "height: 180px",
          "display: flex",
          "flex-direction: column",
          "justify-content: space-between",
          "align-items: stretch",
          "gap: 12px",
          "padding: 16px 20px",
          "margin: 4px",
          "background-color: #111827",
          "color: white",
          "border: 2px solid #374151",
          "border-radius: 12px / 8px",
          "opacity: 0.95",
          "overflow: hidden",
          "position: relative",
          "transform: translateX(8px) translateY(4px) scale(1)",
          "transform-origin: 0 0",
          "box-shadow: 0 8px 24px rgba(0,0,0,0.25)",
          "background-image: linear-gradient(to bottom right, rgba(255,255,255,0.08), transparent)",
        ].join("; "),
        children: [
          {
            tagName: "div",
            style:
              "width: 100%; height: 48px; background-color: rgba(255,255,255,0.08); border-radius: 8px",
          },
          {
            tagName: "div",
            style: "width: 60%; height: 24px; background-color: #60a5fa; opacity: 0.8",
          },
        ],
      },
      { width: 320, height: 180 },
    );

    expect(result.width).toBe(320);
    expect(result.height).toBe(180);
    expect(result.children).toHaveLength(2);
  });

  it("parses text truncation and typography styles", async () => {
    const result = await renderer.measure(
      {
        tagName: "div",
        style: "width: 360px; padding: 12px; background-color: #f3f4f6",
        children: {
          tagName: "div",
          style: [
            "width: 100%",
            "display: flex",
            "font-size: 20px",
            "font-weight: 700",
            "line-height: 1.3",
            "letter-spacing: -0.02em",
            "color: #111827",
            "text-align: left",
            "text-transform: none",
            "text-decoration: underline",
            "text-decoration-thickness: 2px",
            "text-shadow: 0 1px 2px rgba(0,0,0,0.15)",
            "text-overflow: ellipsis",
            "line-clamp: 1",
            "overflow: hidden",
            "word-break: break-all",
            "text-wrap: pretty",
          ].join("; "),
          children:
            "This is a long text node used to validate CSS parsing for typography and truncation related style properties.",
        },
      },
      { width: 360 },
    );

    expect(result.width).toBe(360);
    expect(result.children).toHaveLength(1);
  });

  it("parses additional sizing and positioning values", async () => {
    const result = await renderer.measure(
      {
        tagName: "div",
        style:
          "width: 400px; height: 220px; position: relative; background-color: white; padding: 8px",
        children: [
          {
            tagName: "div",
            style: [
              "position: absolute",
              "top: 10px",
              "right: 12px",
              "width: 50%",
              "min-height: 32px",
              "max-width: 200px",
              "background-color: tomato",
              "border-radius: 9999px",
            ].join("; "),
          },
          {
            tagName: "div",
            style:
              "width: 100%; height: 100%; display: flex; align-items: center; justify-content: center",
            children: { tagName: "div", style: "font-size: 16px; color: black", children: "ok" },
          },
        ],
      },
      { width: 400, height: 220 },
    );

    expect(result.width).toBe(400);
    expect(result.height).toBe(220);
  });
});
