import { blogPlugin } from "@fumapress/blog";
import { Analytics } from "@vercel/analytics/react";
import { generate as generateOgNode } from "fumadocs-ui/og/takumi";
import { createPress, recommendedPreset, selectTreeRoot, type HeadTag } from "fumapress";
import { lucideIconsPlugin } from "fumadocs-core/source/plugins/lucide-icons";
import { linkValidationPlugin } from "fumapress/plugins/link-validation";
import { rssPlugin } from "fumapress/plugins/rss";
import { oramaSearchPlugin } from "fumapress/plugins/orama-search";
import { Newspaper, Shovel, Sparkles } from "lucide-react";
import { googleFonts } from "takumi-js/helpers";
import serif from "@fontsource-variable/noto-serif/files/noto-serif-latin-wght-normal.woff2?url";
import wasmModule from "takumi-js/wasm";
import { blog, docs } from "./.source/server";
import sticker from "./public/sticker.svg?raw";
import { baseOptions, SITE_NAME, SITE_URL } from "./app/layout-config";
import { SearchDialog } from "./app/components/search/dialog";
import { BlogCard } from "./app/components/blog-card";
import { BlogIndex, BlogPostView, BlogTag, BlogTags } from "./app/components/blog";
import { OutdatedNotice } from "./app/components/outdated";
import { i18n, localeOf, localize, type Translation } from "./app/lib/i18n";
import { sourceHash } from "./app/lib/translation";

const SITE_HEAD: HeadTag[] = [
  { tag: "meta", attrs: { name: "twitter:card", content: "summary_large_image" } },
  { tag: "meta", attrs: { name: "twitter:image:width", content: "1200" } },
  { tag: "meta", attrs: { name: "twitter:image:height", content: "630" } },
  { tag: "meta", attrs: { name: "twitter:creator", content: "@kanewang_" } },
  { tag: "meta", attrs: { name: "twitter:site", content: "@kanewang_" } },
  { tag: "meta", attrs: { property: "og:site_name", content: SITE_NAME } },
  { tag: "meta", attrs: { property: "og:type", content: "website" } },
  { tag: "link", attrs: { rel: "icon", type: "image/svg+xml", href: "/logo.svg" } },
];

/** The share image fonts of each language: the card's own, then the glyphs it lacks. */
function cardFonts(family: { name: string; weight: number[] }) {
  return Object.fromEntries(
    i18n.languages.map((lang) => {
      const { cardFont } = localeOf(lang);
      const fallback = cardFont ? [{ name: cardFont, weight: family.weight }] : [];

      return [lang, googleFonts([family, ...fallback])];
    }),
  );
}

const OG_FONTS = cardFonts({ name: "Noto Serif", weight: [600, 800] });
const BLOG_OG_FONTS = cardFonts({ name: "Geist", weight: [400, 600] });

const AUTHORS = {
  kane: {
    name: "Kane Wang",
    url: "https://github.com/kane50613",
    image: "https://github.com/kane50613.png?size=40",
  },
};

export const app = createPress(
  {
    docs: docs.toFumadocsSource({ baseDir: "docs" }),
    blog: blog.toFumadocsSource({ baseDir: "blog" }),
  },
  { i18n, loaderPlugins: [lucideIconsPlugin()] },
).plugins(
  oramaSearchPlugin(),
  linkValidationPlugin(),
  blogPlugin({
    source: "blog",
    authors: AUTHORS,
  }),
  i18n.languages.map((lang) =>
    rssPlugin({
      path: localize(lang, "/blog/rss.xml"),
      title: `${SITE_NAME} ${localeOf(lang).blog}`,
      language: lang,
      alternateLink: false,
      getItem(page) {
        if (page.type !== "blog" || page.locale !== lang) {
          return;
        }

        return {
          title: page.data.title,
          description: page.data.description,
          link: this.absoluteUrl(page.url),
          pubDate: page.data.date,
          categories: page.data.tags,
        };
      },
    }),
  ),
  {
    name: "docs:outdated",
    async slots({ page }) {
      if (!page || page.locale === i18n.defaultLanguage) {
        return;
      }

      const english = (await this.getLoader()).getPage(page.slugs, i18n.defaultLanguage);

      if (!english || page.data.source === sourceHash(await english.data.getText("raw"))) {
        return;
      }

      return [
        {
          name: "docs:outdated",
          region: "body-wrapper",
          component: OutdatedNotice,
          props: { lang: page.locale, url: english.url },
        },
      ];
    },
  },
);

export default app.config({
  preset: recommendedPreset({
    search: false,
    rss: false,
    ogImage: {
      getImage(page) {
        if (page.type === "blog") {
          return {
            node: (
              <BlogCard
                title={page.data.title}
                description={page.data.description}
                authors={page.data.authors.map((author) => AUTHORS[author].name)}
                date={page.data.date}
                tags={page.data.tags}
                lang={page.locale}
              />
            ),
            options: { fonts: BLOG_OG_FONTS[page.locale ?? i18n.defaultLanguage] },
          };
        }

        return {
          node: generateOgNode({
            title: page.data.title,
            description: page.data.description,
            primaryColor: "hsla(354, 90%, 54%, 0.3)",
            primaryTextColor: "#ff3535",
            icon: <img src={sticker} alt="Takumi" style={{ height: "4rem" }} />,
          }),
          options: { fonts: OG_FONTS[page.locale ?? i18n.defaultLanguage] },
        };
      },
      options: {
        module: wasmModule,
      },
    },
  }),
  site: {
    name: SITE_NAME,
    baseUrl: SITE_URL,
    hreflang: Object.fromEntries(
      i18n.languages.map((lang) => [lang, localeOf(lang).hreflang ?? lang]),
    ),
    git: {
      user: "kane50613",
      repo: "takumi",
      branch: "master",
      rootDir: "docs",
    },
  },
  head({ page, lang }) {
    const markdown: HeadTag[] = page
      ? [
          {
            tag: "link",
            attrs: { rel: "alternate", type: "text/markdown", href: `${page.url}.md` },
          },
        ]
      : [];

    if (page?.type === "blog") {
      return [
        ...markdown,
        { tag: "title", children: `${page.data.searchTitle ?? page.data.title} · ${SITE_NAME}` },
        {
          tag: "meta",
          attrs: { property: "og:image:alt", content: `${page.data.title} — ${SITE_NAME}` },
        },
        { tag: "meta", attrs: { property: "og:type", content: "article" } },
        {
          tag: "meta",
          attrs: { property: "article:published_time", content: page.data.date.toISOString() },
        },
        {
          tag: "meta",
          attrs: { property: "article:author", content: "https://github.com/kane50613" },
        },
        ...page.data.tags.map((tag): HeadTag => ({
          tag: "meta",
          attrs: { property: "article:tag", content: tag },
        })),
      ];
    }

    if (page) {
      return [
        ...markdown,
        // Docs text is set in the serif. Every other page preloads its own in `Site`.
        {
          tag: "link",
          attrs: {
            rel: "preload",
            as: "font",
            type: "font/woff2",
            href: serif,
            crossorigin: "anonymous",
          },
        },
        { tag: "title", children: `${page.data.searchTitle ?? page.data.title} · ${SITE_NAME}` },
        {
          tag: "meta",
          attrs: { property: "og:image:alt", content: `${page.data.title} — ${SITE_NAME}` },
        },
      ];
    }

    return [
      ...SITE_HEAD,
      {
        tag: "link",
        attrs: {
          rel: "alternate",
          type: "application/rss+xml",
          title: `${SITE_NAME} ${localeOf(lang).blog}`,
          href: localize(lang, "/blog/rss.xml"),
        },
      },
    ];
  },
  ui: {
    layoutProps: {
      nav: baseOptions.nav,
      githubUrl: baseOptions.githubUrl,
    },
    providerProps: {
      theme: { hotKey: false },
      search: { enabled: true, SearchDialog },
    },
    renderRoot({ lang, head, children }) {
      return (
        <html lang={lang ?? "en"} suppressHydrationWarning>
          <head>{head}</head>
          <body className="flex flex-col min-h-screen">
            {children}
            <Analytics />
          </body>
        </html>
      );
    },
    async renderPage(props) {
      const { lang } = props;
      let translations: Translation[];

      if ("page" in props) {
        const source = await this.getLoader();

        translations = i18n.languages.flatMap((other) => {
          const page = source.getPage(props.page.slugs, other);
          return page ? [{ lang: other, url: page.url }] : [];
        });
      } else {
        const current = (await this.getPageRoutes())
          .flatMap((route) => route.pages)
          .find((page) => page.path === props.pageData.url);

        translations = (current?.translations ?? []).flatMap((page) =>
          page.lang ? [{ lang: page.lang, url: page.path }] : [],
        );
      }

      translations = translations.filter((translation) => translation.lang !== lang);
      const language = { lang, translations };

      switch (props.type) {
        case "docs":
          return props.renderDefault({
            layout: "spacious",
            layoutProps: {
              tree: selectTreeRoot(props.layoutProps.tree, "docs"),
              tabs: false,
              links: [
                { icon: <Shovel />, text: "Playground", url: "/playground" },
                { icon: <Sparkles />, text: "Showcase", url: "/showcase" },
                { icon: <Newspaper />, text: localeOf(lang).blog, url: localize(lang, "/blog") },
                ...translations.map((translation) => ({
                  text: localeOf(translation.lang).name,
                  url: translation.url,
                })),
              ],
            },
          });
        case "blog":
          return (
            <BlogPostView
              {...language}
              post={props.post}
              newer={props.newer}
              older={props.older}
              toc={await this.getPageToc(props.page)}
            >
              {props.body}
            </BlogPostView>
          );
        case "blog.index":
          return <BlogIndex {...language} posts={props.posts} />;
        case "blog.tag":
          return <BlogTag {...language} tag={props.tag} posts={props.posts} />;
        case "blog.tags":
          return <BlogTags {...language} tags={props.tags} />;
      }
    },
  },
});
