import { Link } from "waku";
import { Seo } from "~/components/seo";
import { Site } from "~/components/site";
import { Wall } from "~/components/wall";
import { showcaseProjects, showcaseTemplates } from "~/data/showcase";

const TITLE = "Showcase · Takumi";
const DESCRIPTION =
  "Share images that other projects draw with Takumi, and templates to start your own from.";
const HEADING = "text-[clamp(3rem,9vw,8rem)] leading-[0.95] font-semibold tracking-[-0.055em]";
const LINK = "font-medium underline underline-offset-4 hover:text-primary";

export default function Showcase() {
  return (
    <Site>
      <Seo title={TITLE} description={DESCRIPTION} />

      <div className="flex flex-wrap items-end justify-between gap-6 px-5 pt-16 pb-10 sm:px-8 sm:pt-24">
        <h1 className={HEADING}>Showcase</h1>
        <a
          href="https://github.com/kane50613/takumi/issues/3074"
          target="_blank"
          rel="noreferrer"
          className={LINK}
        >
          Add yours
        </a>
      </div>
      <Wall projects={showcaseProjects} />

      <div className="px-5 pt-24 pb-10 sm:px-8 sm:pt-32">
        <h2 className={HEADING}>Templates</h2>
      </div>
      <ul className="grid gap-x-6 gap-y-10 px-5 pb-28 sm:grid-cols-2 sm:px-8 lg:grid-cols-3">
        {showcaseTemplates.map(({ title, image, href }) => (
          <li key={title}>
            <Link to={href} className="group block outline-offset-4 focus-visible:outline-2">
              <img
                src={image}
                alt=""
                width={1200}
                height={630}
                loading="lazy"
                decoding="async"
                className="h-auto w-full rounded-3xl bg-card"
              />
              <span className="mt-3 block font-medium group-hover:text-primary">{title}</span>
            </Link>
          </li>
        ))}
      </ul>
    </Site>
  );
}

export async function getConfig() {
  return {
    render: "static" as const,
    autoI18n: false,
  };
}
