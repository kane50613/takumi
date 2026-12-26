import { transformerMetaHighlight } from "@shikijs/transformers";
import { rehypeCodeDefaultOptions, remarkMdxMermaid } from "fumadocs-core/mdx-plugins";
import { defineConfig, defineDocs } from "fumadocs-mdx/config";
import lastModified from "fumadocs-mdx/plugins/last-modified";
import { metaSchema, pageSchema } from "fumapress/schema";
import { transformerTwoslash } from "fumadocs-twoslash";
import { createFileSystemTypesCache } from "fumadocs-twoslash/cache-fs";
import type { ShikiTransformer } from "shiki";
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
    postprocess: {
      includeProcessedMarkdown: true,
    },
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
      searchTitle: z.string().optional(),
      date: z.coerce.date(),
      authors: z.array(z.enum(["kane"])),
      tags: z.tuple([z.enum(["Guide", "Product", "Tech"])]),
      /** The cover, 2400 by 1200. */
      image: z.string(),
      ...translation,
    }),
    postprocess: {
      includeProcessedMarkdown: true,
    },
  },
});

export default defineConfig({
  plugins: [lastModified()],
  mdxOptions: {
    remarkPlugins: [remarkMdxMermaid],
    // An imported image loses its size, and a wrong `srcset` density then shrinks it.
    remarkImageOptions: { useImport: false },
    remarkStructureOptions: {
      mdxTypes: (node) =>
        node.name === "td" || node.name === "th" || !node.children || node.children.length === 0,
    },
    rehypeCodeOptions: {
      themes: {
        light: "github-light-default",
        dark: "github-dark-default",
      },
      // GitHub's gray and purple are too pale on the gray of a code block.
      colorReplacements: {
        "github-light-default": { "#6e7781": "#59636e", "#8250df": "#6639ba" },
      },
      langs: ["ts", "tsx", "js", "svelte", "astro"],
      transformers: [
        ...(rehypeCodeDefaultOptions.transformers ?? []),
        transformerMetaHighlight(),
        transformerTwoslash({
          twoslashOptions: {
            compilerOptions: {
              moduleResolution: "bundler",
              jsx: "preserve",
              baseUrl: undefined,
              types: ["bun", "react"],
            },
          },
          typesCache: createFileSystemTypesCache({
            dir: ".waku/twoslash",
            cwd: process.cwd(),
          }),
        }) as ShikiTransformer,
      ],
    },
  },
});
