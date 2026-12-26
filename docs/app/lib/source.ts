import { metaSchema, pageSchema } from "fumadocs-core/source/schema";
import { defineDocs } from "fumadocs-mdx/macro";
import * as z from "zod";

/** A translation records the English text it was made from, see `scripts/translations.ts`. */
const translation = { source: z.string().optional() };

export const docs = defineDocs({
  dir: "content/docs",
  docs: {
    schema: pageSchema.extend({
      index: z.boolean().optional(),
      /** What the browser tab and search results show, where `title` alone would not say enough. */
      searchTitle: z.string().optional(),
      ...translation,
    }),
    lastModified: true,
  },
  meta: {
    schema: metaSchema,
  },
});

export const blog = defineDocs({
  dir: "content/blog",
  docs: {
    schema: pageSchema.extend({
      description: z.string(),
      date: z.coerce.date(),
      authors: z.array(z.enum(["kane"])),
      tags: z.tuple([z.enum(["Product", "Tech"])]),
      /** The cover, 2400 by 1200. */
      image: z.string(),
      ...translation,
    }),
    lastModified: true,
  },
});
