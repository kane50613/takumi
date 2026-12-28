import { createHash } from "node:crypto";
import { frontmatter } from "fumadocs-core/content/md/frontmatter";
import * as z from "zod";

const fields = z.object({
  title: z.string(),
  description: z.string().optional(),
  source: z.coerce.string().optional(),
});

export function readPage(file: string) {
  const { data, content } = frontmatter(file);
  return { ...fields.parse(data), content };
}

/** What a translation records about the English file it was made from. */
export function sourceHash(file: string): string {
  const { title, description, content } = readPage(file);
  const text = JSON.stringify([title, description, content.trim()]);

  return createHash("sha256").update(text).digest("hex").slice(0, 12);
}
