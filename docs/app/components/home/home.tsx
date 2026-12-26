import { Link } from "waku";
import { showcaseProjects } from "~/data/showcase";
import { baseOptions } from "~/layout-config";
import { Wall } from "../wall";
import { InstallCommand } from "./install";
import { Panels } from "./panels";
import { PauseButton } from "./pause";
import { Stage } from "./stage";

const WALL = new Set([
  "https://dcard.tw",
  "https://tanstack.com",
  "https://fumadocs.dev/",
  "https://lu.ma",
  "https://swetrix.com",
  "https://seedcord.org/",
  "https://bookhive.buzz",
  "https://stepperize.com",
]);
const NEXT = [
  ["Docs", "/docs"],
  ["Playground", "/playground"],
  ["Showcase", "/showcase"],
  ["Blog", "/blog"],
  ["GitHub", baseOptions.githubUrl],
] as const;

export function Home() {
  return (
    <>
      <section className="flex h-[calc(100svh-3.5rem)] min-h-[34rem] max-sm:h-[calc(88svh-3.5rem)] flex-col">
        <Stage />
        <div className="flex flex-wrap items-end justify-between gap-x-10 gap-y-3 px-5 pb-6 sm:px-8 sm:pb-8">
          <div className="flex items-end justify-between gap-4 max-[52rem]:w-full">
            <h1 className="max-w-[22rem] text-[1.375rem] leading-[1.25] font-medium tracking-[-0.02em] sm:text-[1.625rem]">
              JSX and CSS to images and PDFs. No browser.
            </h1>
            <PauseButton className="-mr-3.5 -mb-1.5 shrink-0" />
          </div>
          <div className="flex flex-wrap items-center justify-between gap-x-7 gap-y-1 whitespace-nowrap max-[52rem]:w-full">
            <InstallCommand />
            <Link
              to="/docs"
              className="inline-flex h-11 items-center bg-foreground px-5 font-medium text-background outline-offset-4 transition-opacity duration-150 hover:opacity-80 focus-visible:outline-2"
            >
              Get started
            </Link>
          </div>
        </div>
      </section>

      <Panels />

      <section aria-labelledby="made">
        <h2
          id="made"
          className="px-5 pt-20 pb-8 text-[clamp(2.5rem,7vw,6rem)] leading-[0.95] font-semibold tracking-[-0.05em] sm:px-8 sm:pt-28 sm:pb-12"
        >
          Made with Takumi
        </h2>
        <Wall projects={showcaseProjects.filter(({ url }) => WALL.has(url))} />
      </section>

      <nav aria-label="Next" className="px-5 py-20 sm:px-8 sm:py-28">
        {NEXT.map(([name, to]) => (
          <Link
            key={to}
            to={to}
            className="block w-fit text-[clamp(3.5rem,13vw,12rem)] leading-[0.95] font-semibold tracking-[-0.06em] outline-none hover:text-primary focus-visible:text-primary"
          >
            {name}
          </Link>
        ))}
      </nav>
    </>
  );
}
