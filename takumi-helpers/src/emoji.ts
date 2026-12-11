import { container, image, text } from "./helpers";
import { type EmojiType, getEmojiUrl, getSegments, isEmojiSegment } from "./emoji-set";
import type { Node, TextNode } from "./types";

export { type EmojiType, isEmojiImageUrl } from "./emoji-set";

/** A codepoint every segment {@link isEmojiSegment} accepts holds. */
const EMOJI_CODEPOINT_REGEX = /[\p{Extended_Pictographic}\p{Regional_Indicator}\u20E3]/u;

function splitTextToNodes(node: TextNode, emojiType: EmojiType): Node[] {
  const nodes: Node[] = [];
  let currentText = "";

  for (const { segment } of getSegments(node.text)) {
    if (isEmojiSegment(segment)) {
      if (currentText) {
        nodes.push(text({ text: currentText }));
        currentText = "";
      }
      nodes.push(
        image({
          src: getEmojiUrl(segment, emojiType),
          style: {
            display: "inline-block",
            width: "1em",
            height: "1em",
            margin: "0 0.05em 0 0.1em",
            verticalAlign: "-0.1em",
          },
        }),
      );
    } else {
      currentText += segment;
    }
  }

  if (currentText) {
    nodes.push(text({ text: currentText }));
  }

  return nodes;
}

/**
 * @deprecated A render's `emoji` option draws emoji in place of their glyphs, which keeps them text
 * for line breaking and the tree for selectors.
 */
// TODO(v3): remove, with the inline `<img>` emoji it builds.
export function extractEmojis(node: Node, emojiType: EmojiType): Node {
  if (node.type === "text") {
    const hasEmoji =
      EMOJI_CODEPOINT_REGEX.test(node.text) &&
      getSegments(node.text).some(({ segment }) => isEmojiSegment(segment));

    if (hasEmoji) {
      const { type: _, ...metadata } = node;
      return container({
        ...metadata,
        children: splitTextToNodes(node, emojiType),
      });
    }
  } else if (node.type === "container" && node.children) {
    return {
      ...node,
      children: node.children.map((child) => (child ? extractEmojis(child, emojiType) : child)),
    };
  }

  return node;
}
