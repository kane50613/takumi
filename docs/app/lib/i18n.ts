import { defineI18n } from "fumadocs-core/i18n";

/** What a language needs, and the words the site draws itself in it. */
interface Locale {
  /** The language's own name, for the link to it. */
  name: string;
  /** For a language code that does not name the script search engines sort by. */
  hreflang?: string;
  /** The Google Fonts family of the glyphs the share image fonts lack. */
  cardFont?: string;
  blog: string;
  menu: string;
  search: string;
  skip: string;
  theme: string;
  morePosts: string;
  contents: string;
  tags: string;
  blogDescription: string;
  tagsDescription: string;
  taggedDescription: (tag: string) => string;
  outdated: string;
  readEnglish: string;
}

const LOCALES = {
  en: {
    name: "English",
    blog: "Blog",
    menu: "Menu",
    search: "Search",
    skip: "Skip to content",
    theme: "Switch between light and dark",
    morePosts: "More posts",
    contents: "On this page",
    tags: "Tags",
    blogDescription:
      "Posts about Takumi, which renders JSX, HTML and CSS to images and PDFs without a browser.",
    tagsDescription: "Every tag on the Takumi blog.",
    taggedDescription: (tag) => `Takumi blog posts tagged ${tag}.`,
    outdated: "The English version of this page is newer.",
    readEnglish: "Read it",
  },
  "zh-TW": {
    name: "繁體中文",
    hreflang: "zh-Hant",
    cardFont: "Noto Sans TC",
    blog: "部落格",
    menu: "選單",
    search: "搜尋",
    skip: "跳到內容",
    theme: "切換淺色與深色",
    morePosts: "其他文章",
    contents: "這一頁的內容",
    tags: "標籤",
    blogDescription: "Takumi 的文章。Takumi 不用瀏覽器就能把 JSX、HTML 和 CSS 算成圖片與 PDF。",
    tagsDescription: "Takumi 部落格的所有標籤。",
    taggedDescription: (tag) => `Takumi 部落格標籤為 ${tag} 的文章。`,
    outdated: "這一頁的英文版比較新。",
    readEnglish: "看英文版",
  },
} satisfies Record<string, Locale>;

type Language = keyof typeof LOCALES;

/** The published languages. A language is added here once it has a page. */
const languages: Language[] = ["en", "zh-TW"];

export const i18n = defineI18n({
  languages,
  defaultLanguage: "en",
  hideLocale: "default-locale",
  fallbackLanguage: null,
  parser: "dot",
});

function isLanguage(value: string): value is Language {
  return value in LOCALES;
}

export function localeOf(lang: string | undefined): Locale {
  return LOCALES[lang && isLanguage(lang) ? lang : i18n.defaultLanguage];
}

export function localize(lang: string | undefined, path: string): string {
  return !lang || lang === i18n.defaultLanguage ? path : `/${lang}${path}`;
}

export function formatDate(lang: string | undefined, date: Date): string {
  return new Intl.DateTimeFormat(lang ?? i18n.defaultLanguage, {
    dateStyle: "long",
    timeZone: "UTC",
  }).format(date);
}

/** A page's other languages, as the language links show them. */
export interface Translation {
  lang: string;
  url: string;
}
