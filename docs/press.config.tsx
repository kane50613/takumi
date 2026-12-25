import { blogPlugin } from "@fumapress/blog";
import { Analytics } from "@vercel/analytics/react";
import { generate as generateOgNode } from "fumadocs-ui/og/takumi";
import { createPress, recommendedPreset, selectTreeRoot, type HeadTag } from "fumapress";
import { lucideIconsPlugin } from "fumadocs-core/source/plugins/lucide-icons";
import { linkValidationPlugin } from "fumapress/plugins/link-validation";
import { oramaSearchPlugin } from "fumapress/plugins/orama-search";
import { Newspaper, Shovel, Sparkles } from "lucide-react";
import { googleFonts } from "takumi-js/helpers";
import wasmModule from "takumi-js/wasm";
import { blog, docs } from "./.source/server";
import sticker from "./public/sticker.svg?raw";
import { baseOptions, SITE_NAME, SITE_URL } from "./app/layout-config";
import { SearchDialog } from "./app/components/search/dialog";
import { BlogIndex, BlogPostView, BlogTag, BlogTags } from "./app/components/blog";

const SITE_HEAD: HeadTag[] = [
  { tag: "meta", attrs: { name: "twitter:card", content: "summary_large_image" } },
  { tag: "meta", attrs: { name: "twitter:image:width", content: "1200" } },
  { tag: "meta", attrs: { name: "twitter:image:height", content: "630" } },
  { tag: "meta", attrs: { name: "twitter:creator", content: "@kanewang_" } },
  { tag: "meta", attrs: { name: "twitter:site", content: "@kanewang_" } },
  { tag: "meta", attrs: { property: "og:site_name", content: SITE_NAME } },
  { tag: "meta", attrs: { property: "og:type", content: "website" } },
  { tag: "link", attrs: { rel: "icon", type: "image/svg+xml", href: "/logo.svg" } },
  { tag: "link", attrs: { rel: "preconnect", href: "https://fonts.googleapis.com" } },
  {
    tag: "link",
    attrs: { rel: "preconnect", href: "https://fonts.gstatic.com", crossorigin: "anonymous" },
  },
  {
    tag: "link",
    attrs: {
      rel: "stylesheet",
      href: "https://fonts.googleapis.com/css2?family=Noto+Serif:ital,wght@0,400..800;1,400..800&family=Geist+Mono:wght@400&display=swap",
    },
  },
];

const OG_FONTS = googleFonts([{ name: "Noto Serif", weight: [600, 800] }]);
const BLOG_OG_FONTS = googleFonts([{ name: "Geist", weight: 600 }]);

export const app = createPress(
  {
    docs: docs.toFumadocsSource({ baseDir: "docs" }),
    blog: blog.toFumadocsSource({ baseDir: "blog" }),
  },
  { loaderPlugins: [lucideIconsPlugin()] },
).plugins(
  oramaSearchPlugin(),
  linkValidationPlugin(),
  blogPlugin({
    source: "blog",
    authors: { kane: { name: "Kane Wang", url: "https://github.com/kane50613" } },
  }),
);

export default app.config({
  preset: recommendedPreset({
    search: false,
    rss: {
      path: "/blog/rss.xml",
      title: `${SITE_NAME} Blog`,
      getItem(page) {
        if (page.type !== "blog") {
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
    },
    ogImage: {
      getImage(page) {
        if (page.type === "blog") {
          return {
            node: (
              <div
                style={{
                  display: "flex",
                  flexDirection: "column",
                  justifyContent: "space-between",
                  width: "100%",
                  height: "100%",
                  padding: 80,
                  backgroundColor: "white",
                  color: "#111111",
                  fontFamily: "Geist",
                }}
              >
                <img
                  src={sticker}
                  alt={SITE_NAME}
                  style={{ height: 96, alignSelf: "flex-start" }}
                />
                <div
                  style={{
                    fontSize: 80,
                    fontWeight: 600,
                    lineHeight: 1.05,
                    letterSpacing: "-0.04em",
                    textWrap: "balance",
                    lineClamp: 4,
                  }}
                >
                  {page.data.title}
                </div>
              </div>
            ),
            options: { fonts: BLOG_OG_FONTS },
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
        };
      },
      options: {
        fonts: OG_FONTS,
        module: wasmModule,
      },
    },
  }),
  site: {
    name: SITE_NAME,
    baseUrl: SITE_URL,
    git: {
      user: "kane50613",
      repo: "takumi",
      branch: "master",
      rootDir: "docs",
    },
  },
  head({ page }) {
    if (page?.type === "blog") {
      return [
        { tag: "title", children: `${page.data.title} · ${SITE_NAME}` },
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
        {
          tag: "meta",
          attrs: { property: "og:image:alt", content: `${page.data.title} — ${SITE_NAME}` },
        },
      ];
    }

    return SITE_HEAD;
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
    renderPage(props) {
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
                { icon: <Newspaper />, text: "Blog", url: "/blog" },
              ],
            },
          });
        case "blog":
          return (
            <BlogPostView post={props.post} newer={props.newer} older={props.older}>
              {props.body}
            </BlogPostView>
          );
        case "blog.index":
          return <BlogIndex posts={props.posts} />;
        case "blog.tag":
          return <BlogTag tag={props.tag} posts={props.posts} />;
        case "blog.tags":
          return <BlogTags tags={props.tags} />;
      }
    },
  },
});
