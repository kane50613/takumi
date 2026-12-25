import type { BlogPost, TagInfo } from "@fumapress/blog";
import { DocsBody } from "fumadocs-ui/layouts/docs/page";
import type { ReactNode } from "react";
import { Link } from "waku";
import { Mark } from "~/components/mark";
import { Seo } from "~/components/seo";
import { Site } from "~/components/site";
import { cn } from "~/lib/utils";

type Post = BlogPost<{ url: string; data: { title: string; description?: string; mark: string } }>;

const HEADING =
  "text-[clamp(3rem,9vw,8rem)] leading-[0.95] font-semibold tracking-[-0.055em] wrap-break-word";
const LINK = "font-medium underline underline-offset-4 hover:text-primary";
export const DATE = new Intl.DateTimeFormat("en-US", { dateStyle: "long", timeZone: "UTC" });

function Cover({ word, className }: { word: string; className: string }) {
  return (
    <div aria-hidden className={className}>
      <Mark word={word} columns={word.length} />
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
        <span key={tag}>#{tag}</span>
      ))}
    </p>
  );
}

function Listing({
  title,
  description,
  path,
  heading,
  action,
  children,
}: {
  title: string;
  description: string;
  path: string;
  heading: string;
  action?: ReactNode;
  children: ReactNode;
}) {
  return (
    <Site>
      <Seo title={title} description={description} path={path} />
      <div className="flex flex-wrap items-end justify-between gap-6 px-5 pt-16 pb-12 sm:px-8 sm:pt-24 sm:pb-16">
        <h1 className={HEADING}>{heading}</h1>
        {action}
      </div>
      <div className="px-5 pb-28 sm:px-8">{children}</div>
    </Site>
  );
}

function Posts({ posts }: { posts: Post[] }) {
  return (
    <ul className="grid gap-x-8 gap-y-14 md:grid-cols-2">
      {posts.map((post) => (
        <li key={post.page.url}>
          <Link to={post.page.url} className="group block outline-offset-4 focus-visible:outline-2">
            <Cover word={post.page.data.mark} className="aspect-5/2" />
            <h2 className="mt-5 text-2xl leading-tight font-semibold tracking-[-0.03em] text-balance group-hover:text-primary">
              {post.page.data.title}
            </h2>
            <p className="mt-2 max-w-[60ch] text-pretty text-muted-foreground">
              {post.page.data.description}
            </p>
            <Byline post={post} />
          </Link>
        </li>
      ))}
    </ul>
  );
}

export function BlogIndex({ posts: [latest, ...rest] }: { posts: Post[] }) {
  return (
    <Site>
      <Seo
        title="Blog · Takumi"
        description="Posts about Takumi, which renders JSX, HTML and CSS to images and PDFs without a browser."
        path="/blog"
      />
      <h1 className="sr-only">Blog</h1>
      {latest && (
        <Link
          to={latest.page.url}
          className="group block -outline-offset-4 focus-visible:outline-2"
        >
          <Cover word={latest.page.data.mark} className="h-[clamp(11rem,38vw,34rem)]" />
          <div className="grid gap-x-16 gap-y-5 px-5 pt-8 sm:px-8 sm:pt-10 lg:grid-cols-[2fr_1fr]">
            <h2 className="text-[clamp(2.25rem,6vw,5.5rem)] leading-[0.98] font-semibold tracking-[-0.05em] text-balance group-hover:text-primary">
              {latest.page.data.title}
            </h2>
            <div className="lg:pt-3">
              <p className="max-w-[45ch] text-lg leading-normal text-pretty">
                {latest.page.data.description}
              </p>
              <Byline post={latest} />
            </div>
          </div>
        </Link>
      )}
      <div className="px-5 pt-20 sm:px-8 sm:pt-28">
        <Posts posts={rest} />
      </div>
      <div className="mt-auto px-5 pt-16 pb-10 sm:px-8">
        <Rss />
      </div>
    </Site>
  );
}

export function BlogTag({ tag, posts }: { tag: TagInfo; posts: Post[] }) {
  return (
    <Listing
      title={`${tag.tag} · Takumi Blog`}
      description={`Takumi blog posts tagged ${tag.tag}.`}
      path={tag.url ?? "/blog/tags"}
      heading={tag.tag}
    >
      <Posts posts={posts} />
    </Listing>
  );
}

export function BlogTags({ tags }: { tags: TagInfo[] }) {
  return (
    <Listing
      title="Tags · Takumi Blog"
      description="Every tag on the Takumi blog."
      path="/blog/tags"
      heading="Tags"
    >
      <ul className="flex flex-wrap gap-x-8 gap-y-4 text-2xl font-semibold tracking-tight">
        {tags.map(({ tag, url }) => (
          <li key={tag}>
            {url && (
              <Link to={url} className="hover:text-primary">
                {tag}
              </Link>
            )}
          </li>
        ))}
      </ul>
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
        <Cover word={page.data.mark} className="h-[clamp(8rem,26vw,24rem)]" />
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
                    #{tag}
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
