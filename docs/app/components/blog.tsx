import type { BlogPost, TagInfo } from "@fumapress/blog";
import { DocsBody } from "fumadocs-ui/layouts/docs/page";
import type { ReactNode } from "react";
import { Link } from "waku";
import { Word } from "~/components/mark";
import { Seo } from "~/components/seo";
import { Site } from "~/components/site";
import { cn } from "~/lib/utils";

type Post = BlogPost<{ url: string; data: { title: string; description?: string } }>;

const LINK = "font-medium underline underline-offset-4 hover:text-primary";
export const DATE = new Intl.DateTimeFormat("en-US", { dateStyle: "long", timeZone: "UTC" });

function Banner({ children }: { children: string }) {
  return (
    <div aria-hidden className="h-[clamp(5.5rem,24vw,21rem)]">
      <Word>{children}</Word>
    </div>
  );
}

function Rss() {
  return (
    <a href="/blog/rss.xml" className={LINK}>
      RSS
    </a>
  );
}

function Day({ date }: { date: Date }) {
  return <time dateTime={date.toISOString().slice(0, 10)}>{DATE.format(date)}</time>;
}

function Byline({ post: { authors, date, tags } }: { post: Post }) {
  return (
    <p className="mt-3 flex flex-wrap gap-x-4 text-sm text-muted-foreground">
      <span className="text-foreground">{authors.map(({ name }) => name).join(", ")}</span>
      {date && <Day date={date} />}
      {tags.map(({ tag }) => (
        <span key={tag}>{tag}</span>
      ))}
    </p>
  );
}

function Listing({
  title,
  description,
  path,
  word,
  children,
}: {
  title: string;
  description: string;
  path: string;
  word: string;
  children: ReactNode;
}) {
  return (
    <Site>
      <Seo title={title} description={description} path={path} />
      <h1 className="sr-only">{word}</h1>
      <Banner>{word}</Banner>
      <div className="px-5 pt-8 pb-16 sm:px-8 sm:pt-10">{children}</div>
      <div className="mt-auto px-5 pb-10 sm:px-8">
        <Rss />
      </div>
    </Site>
  );
}

function Tags({ tags }: { tags: TagInfo[] }) {
  return (
    <nav
      aria-label="Tags"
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

function Posts({ posts, sameTag = false }: { posts: Post[]; sameTag?: boolean }) {
  return (
    <ul className="grid gap-y-12 sm:gap-y-14">
      {posts.map((post) => (
        <li key={post.page.url}>
          <Link
            to={post.page.url}
            className={cn(
              "group grid gap-x-10 gap-y-4 outline-offset-4 focus-visible:outline-2",
              !sameTag && "sm:grid-cols-[15rem_1fr]",
            )}
          >
            {!sameTag && (
              <div aria-hidden className="h-24 w-60">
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
              <Byline post={post} />
            </div>
          </Link>
        </li>
      ))}
    </ul>
  );
}

export function BlogIndex({ posts }: { posts: Post[] }) {
  const [latest, ...rest] = posts;
  const tags = [
    ...new Map(posts.flatMap((post) => post.tags).map((tag) => [tag.tag, tag])).values(),
  ];

  return (
    <Listing
      title="Blog · Takumi"
      description="Posts about Takumi, which renders JSX, HTML and CSS to images and PDFs without a browser."
      path="/blog"
      word="Blog"
    >
      {tags.length > 1 && <Tags tags={tags} />}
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
            <Byline post={latest} />
          </div>
        </Link>
      )}
      <Posts posts={rest} />
    </Listing>
  );
}

export function BlogTag({ tag, posts }: { tag: TagInfo; posts: Post[] }) {
  return (
    <Listing
      title={`${tag.tag} · Takumi Blog`}
      description={`Takumi blog posts tagged ${tag.tag}.`}
      path={tag.url ?? "/blog/tags"}
      word={tag.tag}
    >
      <Posts posts={posts} sameTag />
    </Listing>
  );
}

export function BlogTags({ tags }: { tags: TagInfo[] }) {
  return (
    <Listing
      title="Tags · Takumi Blog"
      description="Every tag on the Takumi blog."
      path="/blog/tags"
      word="Blog"
    >
      <Tags tags={tags} />
    </Listing>
  );
}

export function BlogPostView({
  post: { page, date, authors, tags },
  newer,
  older,
  children,
}: {
  post: Post;
  newer?: Post;
  older?: Post;
  children: ReactNode;
}) {
  return (
    <Site>
      <article className="pb-28">
        <Banner>{tags[0].tag}</Banner>
        <div className="mx-auto w-full max-w-[calc(40rem+2.5rem)] px-5">
          <h1 className="pt-12 text-[clamp(2.25rem,6vw,3.75rem)] leading-[1.02] font-semibold tracking-[-0.045em] text-balance wrap-break-word sm:pt-16">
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
            {date && <Day date={date} />}
            {tags.map(
              ({ tag, url }) =>
                url && (
                  <Link key={tag} to={url} className="hover:text-primary">
                    {tag}
                  </Link>
                ),
            )}
          </p>
          <DocsBody className="post mt-12">{children}</DocsBody>
          <p className="mt-16">
            <Rss />
          </p>
          {(newer || older) && (
            <nav aria-label="More posts" className="mt-12 grid gap-8 sm:grid-cols-2">
              {newer && <Neighbor label="Newer" post={newer} />}
              {older && (
                <Neighbor label="Older" post={older} className="sm:col-start-2 sm:text-end" />
              )}
            </nav>
          )}
        </div>
      </article>
    </Site>
  );
}

function Neighbor({ label, post, className }: { label: string; post: Post; className?: string }) {
  return (
    <Link to={post.page.url} className={cn("group block", className)}>
      <span className="block text-sm text-muted-foreground">{label}</span>
      <span className="mt-1 block font-medium text-balance group-hover:text-primary">
        {post.page.data.title}
      </span>
    </Link>
  );
}
