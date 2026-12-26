import type { BlogPost, TagInfo } from "@fumapress/blog";
import type { TOCItemType } from "fumadocs-core/toc";
import { DocsBody } from "fumadocs-ui/layouts/docs/page";
import type { ReactNode } from "react";
import { Link } from "waku";
import { Contents } from "~/components/contents";
import { PostJsonLd, Seo } from "~/components/seo";
import { Site } from "~/components/site";
import { formatDate, localeOf, localize, type Translation } from "~/lib/i18n";
import { cn } from "~/lib/utils";

type Post = BlogPost<{ url: string; data: { title: string; description?: string; image: string } }>;

const LINK = "font-medium underline underline-offset-4 hover:text-primary";

/** The language a page is in, and the others it exists in. */
export interface PageLanguage {
  lang?: string;
  translations?: Translation[];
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

function Cover({ post, isLatest }: { post: Post; isLatest?: boolean }) {
  return (
    <img
      src={post.page.data.image}
      alt=""
      width={2400}
      height={1200}
      loading={isLatest ? "eager" : "lazy"}
      className={cn("aspect-2/1 w-full object-cover", isLatest && "lg:aspect-5/2")}
    />
  );
}

function Listing({
  title,
  description,
  heading,
  children,
  ...language
}: PageLanguage & {
  title: string;
  description: string;
  heading: string;
  children: ReactNode;
}) {
  return (
    <Site {...language}>
      <Seo title={title} description={description} />
      <div className="px-5 pt-8 pb-20 sm:px-8 sm:pt-12">
        <div className="mb-8 flex items-baseline justify-between sm:mb-10">
          <h1 className="text-[clamp(2.5rem,7vw,6rem)] leading-[0.95] font-semibold tracking-[-0.05em]">
            {heading}
          </h1>
          <a href={localize(language.lang, "/blog/rss.xml")} className={LINK}>
            RSS
          </a>
        </div>
        {children}
      </div>
    </Site>
  );
}

function Tags({ tags, lang }: { tags: TagInfo[]; lang?: string }) {
  return (
    <nav
      aria-label={localeOf(lang).tags}
      className="mb-10 flex flex-wrap gap-x-6 gap-y-2 text-lg font-medium"
    >
      {tags.map((tag) => (
        <TagLink key={tag.tag} tag={tag} />
      ))}
    </nav>
  );
}

function TagLink({ tag: { tag, url } }: { tag: TagInfo }) {
  return (
    url && (
      <Link to={url} className="hover:text-primary">
        {tag}
      </Link>
    )
  );
}

function Posts({ posts, lang }: { posts: Post[]; lang?: string }) {
  return (
    <ul className="grid gap-x-6 gap-y-14 sm:grid-cols-2 lg:grid-cols-3">
      {posts.map((post) => (
        <li key={post.page.url}>
          <Link to={post.page.url} className="group block outline-offset-4 focus-visible:outline-2">
            <Cover post={post} />
            <h2 className="mt-5 text-2xl leading-[1.1] font-semibold tracking-[-0.03em] text-balance group-hover:text-primary">
              {post.page.data.title}
            </h2>
            <Byline post={post} lang={lang} />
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
      heading={words.blog}
    >
      {tags.length > 1 && <Tags tags={tags} lang={lang} />}
      {latest && (
        <Link
          to={latest.page.url}
          className="group mb-20 block outline-offset-4 focus-visible:outline-2 sm:mb-28"
        >
          <Cover post={latest} isLatest />
          <div className="mt-6 grid gap-x-16 gap-y-4 sm:mt-8 lg:grid-cols-[2fr_1fr]">
            <h2 className="text-[clamp(2rem,4.5vw,4rem)] leading-none font-semibold tracking-[-0.045em] text-balance group-hover:text-primary">
              {latest.page.data.title}
            </h2>
            <div>
              <p className="max-w-[45ch] text-lg leading-normal text-pretty">
                {latest.page.data.description}
              </p>
              <Byline post={latest} lang={lang} />
            </div>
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
      heading={tag.tag}
    >
      <Posts posts={posts} lang={language.lang} />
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
      heading={words.tags}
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
        <aside className="max-lg:hidden lg:sticky lg:top-10 lg:max-h-[calc(100dvh-5rem)] lg:self-start lg:overflow-y-auto">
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
            {tags.map((tag) => (
              <TagLink key={tag.tag} tag={tag} />
            ))}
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
