import { githubLightDefault } from "@pierre/highlights/themes";
import { transformerMetaHighlight } from "@shikijs/transformers";
import { rehypeCodeDefaultOptions, remarkMdxMermaid } from "fumadocs-core/mdx-plugins";
import { defineConfig } from "fumadocs-mdx/config";
import { transformerTwoslash } from "fumadocs-twoslash";
import { createFileSystemTypesCache } from "fumadocs-twoslash/cache-fs";
import type { ShikiTransformer } from "shiki";

/** GitHub's own purple is too pale on the gray of a code block. */
const purple = "#6639ba";
const light: typeof githubLightDefault = {
  ...githubLightDefault,
  style: {
    ...githubLightDefault.style,
    syntax: {
      ...githubLightDefault.style.syntax,
      function: purple,
      "function.method": purple,
      "function.special.definition": purple,
    },
  },
};

export default defineConfig({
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
        light,
        dark: "github-dark-default",
      },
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
