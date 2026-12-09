import { describe, expect, it } from "bun:test";
import { emojiImages, extractEmojis } from "../src/emoji";
import { container, image, text } from "../src/helpers";

const emojiImage = (src: string) =>
  image({
    src,
    style: {
      display: "inline-block",
      width: "1em",
      height: "1em",
      margin: "0 0.05em 0 0.1em",
      verticalAlign: "-0.1em",
    },
  });

const twemojiImage = (code: string) =>
  emojiImage(`https://cdn.jsdelivr.net/gh/jdecked/twemoji@17.0.2/assets/svg/${code}.svg`);

describe("emoji", () => {
  describe("extractEmojis", () => {
    it("should not modify text without emoji", () => {
      const node = text("Hello, world!");
      const result = extractEmojis(node, "twemoji");
      expect(result).toEqual(node);
    });

    it("should keep marks that only join or modify emoji as text", () => {
      const node = text("#1 *2 \u200D\uFE0F\u{1F3FB} é");

      expect(extractEmojis(node, "twemoji")).toEqual(node);
    });

    it("should extract simple emoji", () => {
      const content = "Hello 😀";
      const node = text(content);
      const result = extractEmojis(node, "twemoji");

      expect(result).toEqual(
        container({
          children: [text("Hello "), twemojiImage("1f600")],
        }),
      );
    });

    it("should handle multi-emoji text", () => {
      const content = "😀 transformation 🚀";
      const node = text(content);
      const result = extractEmojis(node, "twemoji");

      expect(result).toEqual(
        container({
          children: [twemojiImage("1f600"), text(" transformation "), twemojiImage("1f680")],
        }),
      );
    });

    it("should handle complex emoji (ZWJ)", () => {
      // Family: Man, Woman, Girl, Boy
      const content = "👨‍👩‍👧‍👦";
      const node = text(content);
      const result = extractEmojis(node, "twemoji");

      expect(result).toEqual(
        container({
          children: [twemojiImage("1f468-200d-1f469-200d-1f467-200d-1f466")],
        }),
      );
    });

    it("should extract regional indicator flags", () => {
      const content = "US flag 🇺🇸";
      const node = text(content);
      const result = extractEmojis(node, "twemoji");

      expect(result).toEqual(
        container({
          children: [text("US flag "), twemojiImage("1f1fa-1f1f8")],
        }),
      );
    });

    it("should extract keycap emojis", () => {
      const content = "Press 1️⃣ now";
      const node = text(content);
      const result = extractEmojis(node, "twemoji");

      expect(result).toEqual(
        container({
          children: [text("Press "), twemojiImage("31-20e3"), text(" now")],
        }),
      );
    });

    it("should support different emoji types", () => {
      const emoji = "😀";
      const configs = [
        {
          type: "twemoji",
          expectedSrc: "https://cdn.jsdelivr.net/gh/jdecked/twemoji@17.0.2/assets/svg/1f600.svg",
        },
        {
          type: "blobmoji",
          expectedSrc: "https://cdn.jsdelivr.net/npm/@svgmoji/blob@2.0.0/svg/1F600.svg",
        },
        {
          type: "noto",
          expectedSrc:
            "https://cdn.jsdelivr.net/gh/googlefonts/noto-emoji@v2.051/svg/emoji_u1f600.svg",
        },
        {
          type: "openmoji",
          expectedSrc: "https://cdn.jsdelivr.net/npm/@svgmoji/openmoji@2.0.0/svg/1F600.svg",
        },
        {
          type: "fluent",
          expectedSrc:
            "https://cdn.jsdelivr.net/gh/shuding/fluentui-emoji-unicode@7a40f1a2d064d76e436813edc0f09b6c8cde5da8/assets/1f600_color.svg",
        },
        {
          type: "fluentFlat",
          expectedSrc:
            "https://cdn.jsdelivr.net/gh/shuding/fluentui-emoji-unicode@7a40f1a2d064d76e436813edc0f09b6c8cde5da8/assets/1f600_flat.svg",
        },
      ] as const;

      for (const config of configs) {
        const node = text(emoji);
        const result = extractEmojis(node, config.type);
        expect(result).toEqual(
          container({
            children: [emojiImage(config.expectedSrc)],
          }),
        );
      }
    });

    it("should keep text-presentation pictographs as text", () => {
      for (const content of ["‼", "\u{1F17F}", "▶", "😀︎", "1︎⃣"]) {
        const node = text(content);
        expect(extractEmojis(node, "twemoji")).toEqual(node);
      }
    });

    it("should extract pictographs forced to emoji presentation", () => {
      const cases = [
        { content: "‼️", code: "203c" },
        { content: "\u{1F17F}️", code: "1f17f" },
        { content: "▶️", code: "25b6" },
        { content: "☝\u{1F3FD}", code: "261d-1f3fd" },
        { content: "❤‍🔥", code: "2764-200d-1f525" },
        { content: "🇺", code: "1f1fa" },
      ];

      for (const { content, code } of cases) {
        const result = extractEmojis(text(content), "twemoji");

        expect(result).toEqual(
          container({
            children: [twemojiImage(code)],
          }),
        );
      }
    });

    it("should preserve metadata when wrapping in container", () => {
      const props = {
        text: "😀",
        id: "my-emoji",
        className: "emoji-class",
        style: { color: "red" },
      };
      const node = text(props);
      const result = extractEmojis(node, "twemoji");

      expect(result).toEqual(
        container({
          id: "my-emoji",
          className: "emoji-class",
          style: { color: "red" },
          children: [twemojiImage("1f600")],
        }),
      );
    });

    it("should recursively process container children", () => {
      const node = container({
        children: [
          text("No emoji"),
          container({
            id: "inner",
            children: [text("Nested 😀")],
          }),
        ],
      });

      const result = extractEmojis(node, "twemoji");

      expect(result).toEqual(
        container({
          children: [
            text("No emoji"),
            container({
              id: "inner",
              children: [
                container({
                  children: [text("Nested "), twemojiImage("1f600")],
                }),
              ],
            }),
          ],
        }),
      );
    });
  });
});

describe("emojiImages", () => {
  const svg = new TextEncoder().encode("<svg/>");
  const fetched: string[] = [];
  const fetch = async (url: string) => {
    fetched.push(url);

    return url.includes("1f600") ? new Response(svg) : new Response(null, { status: 404 });
  };
  const images = emojiImages("twemoji", { fetch });

  it("fetch an emoji cluster's image from its set", async () => {
    expect(await images("😀")).toEqual(svg);
    expect(fetched.at(-1)).toBe(
      "https://cdn.jsdelivr.net/gh/jdecked/twemoji@17.0.2/assets/svg/1f600.svg",
    );
  });

  it("leave out a cluster that is no emoji or that the set lacks", async () => {
    const before = fetched.length;

    expect(await images("中")).toBeUndefined();
    expect(fetched.length).toBe(before);
    expect(await images("🫨")).toBeUndefined();
  });

  it("leave out an image past the byte limit", async () => {
    expect(await emojiImages("twemoji", { fetch, maxBytes: 2 })("😀")).toBeUndefined();
  });
});
