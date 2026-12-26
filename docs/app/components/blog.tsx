import type { BlogPost, TagInfo } from "@fumapress/blog";
import type { TOCItemType } from "fumadocs-core/toc";
import { DocsBody } from "fumadocs-ui/layouts/docs/page";
import type { ReactNode } from "react";
import { Link } from "waku";
import { Contents } from "~/components/contents";
import { Word } from "~/components/mark";
import { PostJsonLd, Seo } from "~/components/seo";
import { Site } from "~/components/site";
import { formatDate, localeOf, localize, type Translation } from "~/lib/i18n";
import { cn } from "~/lib/utils";

type Post = BlogPost<{ url: string; data: { title: string; description?: string } }>;

const LINK = "font-medium underline underline-offset-4 hover:text-primary";

/** The language a page is in, and the others it exists in. */
export interface PageLanguage {
  lang?: string;
  translations?: Translation[];
}

function Rss({ lang }: { lang?: string }) {
  return (
    <a href={localize(lang, "/blog/rss.xml")} className={LINK}>
      RSS
    </a>
  );
}

function Day({ date, lang }: { date: Date; lang?: string }) {
  return <time dateTime={date.toISOString().slice(0, 10)}>{formatDate(lang, date)}</time>;
}

function Byline({ post: { authors, date }, lang }: { post: Post; lang?: string }) {
  return (
    <p className="mt-3 flex flex-wrap gap-x-4 text-sm text-muted-foreground">
      <span className="text-foreground">{authors.map(({ name }) => name).join(", ")}</span>
      {date && <Day date={date} lang={lang} />}
    </p>
  );
}

function Listing({
  title,
  description,
  word,
  children,
  ...language
}: PageLanguage & {
  title: string;
  description: string;
  word: string;
  children: ReactNode;
}) {
  return (
    <Site {...language}>
      <Seo title={title} description={description} />
      <h1 className="sr-only">{word}</h1>
      <div className="px-5 pt-8 pb-16 sm:px-8 sm:pt-10">
        <div className="mb-12 h-14 sm:mb-16 sm:h-20">
          <Word>{word}</Word>
        </div>
        {children}
      </div>
      <div className="mt-auto px-5 pb-10 sm:px-8">
        <Rss lang={language.lang} />
      </div>
    </Site>
  );
}

function Tags({ tags, lang }: { tags: TagInfo[]; lang?: string }) {
  return (
    <nav
      aria-label={localeOf(lang).tags}
      className="mb-10 flex flex-wrap gap-x-6 gap-y-2 text-lg font-medium sm:mb-14"
    >
      {tags.map(
        ({ tag, url }) =>
          url && (
            <Link key={tag} to={url} className="hover:text-primary">
              {tag}
            </Link>
          ),
      )}
    </nav>
  );
}

function Posts({
  posts,
  sameTag = false,
  lang,
}: {
  posts: Post[];
  sameTag?: boolean;
  lang?: string;
}) {
  return (
    <ul className="grid gap-y-12 sm:gap-y-14">
      {posts.map((post) => (
        <li key={post.page.url}>
          <Link
            to={post.page.url}
            className={cn(
              "group grid gap-x-10 gap-y-4 outline-offset-4 focus-visible:outline-2",
              !sameTag && "sm:grid-cols-[14rem_1fr]",
            )}
          >
            {!sameTag && (
              <div className="h-8 sm:pt-1">
                <Word>{post.tags[0].tag}</Word>
              </div>
            )}
            <div>
              <h2 className="text-3xl leading-[1.1] font-semibold tracking-[-0.035em] text-balance group-hover:text-primary">
                {post.page.data.title}
              </h2>
              <p className="mt-2 max-w-[60ch] text-pretty text-muted-foreground">
                {post.page.data.description}
              </p>
              <Byline post={post} lang={lang} />
            </div>
          </Link>
        </li>
      ))}
    </ul>
  );
}

export function BlogIndex({ posts, ...language }: PageLanguage & { posts: Post[] }) {
  const { lang } = language;
  const words = localeOf(lang);
  const [latest, ...rest] = posts;
  const tags = [
    ...new Map(posts.flatMap((post) => post.tags).map((tag) => [tag.tag, tag])).values(),
  ];

  return (
    <Listing
      {...language}
      title={`${words.blog} · Takumi`}
      description={words.blogDescription}
      word="Blog"
    >
      {tags.length > 1 && <Tags tags={tags} lang={lang} />}
      {latest && (
        <Link
          to={latest.page.url}
          className="group mb-20 grid gap-x-16 gap-y-5 outline-offset-4 focus-visible:outline-2 sm:mb-28 lg:grid-cols-[2fr_1fr]"
        >
          <h2 className="text-[clamp(2.25rem,6vw,5.5rem)] leading-[0.98] font-semibold tracking-[-0.05em] text-balance group-hover:text-primary">
            {latest.page.data.title}
          </h2>
          <div className="lg:pt-3">
            <p className="max-w-[45ch] text-lg leading-normal text-pretty">
              {latest.page.data.description}
            </p>
            <Byline post={latest} lang={lang} />
          </div>
        </Link>
      )}
      <Posts posts={rest} lang={lang} />
    </Listing>
  );
}

export function BlogTag({
  tag,
  posts,
  ...language
}: PageLanguage & { tag: TagInfo; posts: Post[] }) {
  const words = localeOf(language.lang);

  return (
    <Listing
      {...language}
      title={`${tag.tag} · Takumi ${words.blog}`}
      description={words.taggedDescription(tag.tag)}
      word={tag.tag}
    >
      <Posts posts={posts} lang={language.lang} sameTag />
    </Listing>
  );
}

export function BlogTags({ tags, ...language }: PageLanguage & { tags: TagInfo[] }) {
  const words = localeOf(language.lang);

  return (
    <Listing
      {...language}
      title={`${words.tags} · Takumi ${words.blog}`}
      description={words.tagsDescription}
      word="Blog"
    >
      <Tags tags={tags} lang={language.lang} />
    </Listing>
  );
}

export function BlogPostView({
  post: { page, date, authors, tags },
  newer,
  older,
  toc = [],
  children,
  ...language
}: PageLanguage & {
  post: Post;
  newer?: Post;
  older?: Post;
  toc?: TOCItemType[];
  children: ReactNode;
}) {
  const { lang } = language;
  const words = localeOf(lang);

  return (
    <Site {...language}>
      <PostJsonLd
        title={page.data.title}
        description={page.data.description}
        url={page.url}
        date={date}
        authors={authors}
        lang={lang}
      />
      <div className="mx-auto grid w-full max-w-[80rem] gap-x-16 gap-y-10 px-5 pt-10 pb-28 sm:px-8 sm:pt-14 lg:grid-cols-[13rem_minmax(0,1fr)]">
        <aside className="lg:sticky lg:top-10 lg:max-h-[calc(100dvh-5rem)] lg:self-start lg:overflow-y-auto">
          <Tag tag={tags[0]} />
          <Contents toc={toc} label={words.contents} />
        </aside>
        <article className="min-w-0">
          <h1 className="max-w-[14em] text-[clamp(2.25rem,5vw,4rem)] leading-[1.02] font-semibold tracking-[-0.045em] text-balance wrap-break-word">
            {page.data.title}
          </h1>
          <p className="mt-5 flex flex-wrap gap-x-4 gap-y-1 text-sm text-muted-foreground">
            {authors.map(({ name, url, image }) => (
              <a
                key={name}
                href={url}
                rel="author"
                className="inline-flex items-center gap-2 text-foreground hover:text-primary"
              >
                {image && (
                  <img src={image} alt="" width={20} height={20} className="rounded-full" />
                )}
                {name}
              </a>
            ))}
            {date && <Day date={date} lang={lang} />}
          </p>
          <DocsBody className="post mt-12">{children}</DocsBody>
          {(newer || older) && (
            <nav
              aria-label={words.morePosts}
              className="mt-16 grid max-w-[40rem] gap-8 sm:grid-cols-2"
            >
              {newer && <Neighbor post={newer} />}
              {older && <Neighbor post={older} className="sm:col-start-2 sm:text-end" />}
            </nav>
          )}
        </article>
      </div>
    </Site>
  );
}

function Tag({ tag: { tag, url } }: { tag: TagInfo }) {
  const word = (
    <div className="h-8">
      <Word>{tag}</Word>
    </div>
  );

  return url ? (
    <Link
      to={url}
      aria-label={tag}
      className="block w-fit outline-offset-4 focus-visible:outline-2"
    >
      {word}
    </Link>
  ) : (
    word
  );
}

function Neighbor({ post, className }: { post: Post; className?: string }) {
  return (
    <Link
      to={post.page.url}
      className={cn("text-lg font-medium text-balance hover:text-primary", className)}
    >
      {post.page.data.title}
    </Link>
  );
}
