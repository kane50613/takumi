import type { BlogPost, TagInfo } from "@fumapress/blog";
import { DocsBody } from "fumadocs-ui/layouts/docs/page";
import type { ReactNode } from "react";
import { Link } from "waku";
import { Seo } from "~/components/seo";
import { Site } from "~/components/site";
import { cn } from "~/lib/utils";

type Post = BlogPost<{ url: string; data: { title: string; description?: string } }>;

const HEADING =
  "text-[clamp(3rem,9vw,8rem)] leading-[0.95] font-semibold tracking-[-0.055em] wrap-break-word";
const LINK = "font-medium underline underline-offset-4 hover:text-primary";
const DATE = new Intl.DateTimeFormat("en-US", { dateStyle: "long", timeZone: "UTC" });

function Day({ date, className }: { date: Date; className?: string }) {
  return (
    <time dateTime={date.toISOString().slice(0, 10)} className={className}>
      {DATE.format(date)}
    </time>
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
      <div className="flex max-w-5xl flex-wrap items-end justify-between gap-6 px-5 pt-16 pb-12 sm:px-8 sm:pt-24 sm:pb-16">
        <h1 className={HEADING}>{heading}</h1>
        {action}
      </div>
      <div className="max-w-5xl px-5 pb-28 sm:px-8">{children}</div>
    </Site>
  );
}

function Posts({ posts }: { posts: Post[] }) {
  return (
    <ul className="flex flex-col gap-12">
      {posts.map(({ page, date }) => (
        <li key={page.url}>
          <Link
            to={page.url}
            className="group grid gap-x-8 gap-y-2 outline-offset-4 focus-visible:outline-2 md:grid-cols-[11rem_1fr]"
          >
            {date && <Day date={date} className="text-sm text-muted-foreground md:pt-2" />}
            <div className="md:col-start-2">
              <h2 className="text-2xl font-semibold tracking-tight text-balance group-hover:text-primary sm:text-3xl">
                {page.data.title}
              </h2>
              <p className="mt-2 max-w-[65ch] text-pretty text-muted-foreground">
                {page.data.description}
              </p>
            </div>
          </Link>
        </li>
      ))}
    </ul>
  );
}

export function BlogIndex({ posts }: { posts: Post[] }) {
  return (
    <Listing
      title="Blog · Takumi"
      description="Posts about Takumi, which renders JSX, HTML and CSS to images and PDFs without a browser."
      path="/blog"
      heading="Blog"
      action={
        <a href="/blog/rss.xml" className={LINK}>
          RSS
        </a>
      }
    >
      <Posts posts={posts} />
    </Listing>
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
      <article className="mx-auto w-full max-w-[calc(65ch+2.5rem)] px-5 pt-16 pb-28 sm:max-w-[calc(65ch+4rem)] sm:px-8 sm:pt-24">
        <h1 className="text-[clamp(2.25rem,7vw,4rem)] leading-[1.02] font-semibold tracking-[-0.04em] text-balance wrap-break-word">
          {page.data.title}
        </h1>
        <p className="mt-6 flex flex-wrap gap-x-4 gap-y-1 text-sm text-muted-foreground">
          {date && <Day date={date} />}
          {authors.map(({ name, url }) => (
            <a key={name} href={url} rel="author" className="text-foreground hover:text-primary">
              {name}
            </a>
          ))}
          {tags.map(
            ({ tag, url }) =>
              url && (
                <Link key={tag} to={url} className="hover:text-primary">
                  #{tag}
                </Link>
              ),
          )}
        </p>
        <DocsBody className="mt-12">{children}</DocsBody>
        {(newer || older) && (
          <nav aria-label="More posts" className="mt-24 grid gap-8 sm:grid-cols-2">
            {newer && <Neighbor label="Newer" post={newer} />}
            {older && (
              <Neighbor label="Older" post={older} className="sm:col-start-2 sm:text-end" />
            )}
          </nav>
        )}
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
