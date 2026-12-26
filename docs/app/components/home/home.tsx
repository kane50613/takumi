import { Link } from "waku";
import { showcaseProjects } from "~/data/showcase";
import { baseOptions } from "~/layout-config";
import { InstallCommand } from "./install";
import { Made } from "./made";
import { Panels } from "./panels";
import { PauseButton } from "./pause";
import { Stage } from "./stage";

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
        <div className="flex items-end justify-between gap-4 px-5 pt-20 pb-8 sm:px-8 sm:pt-28 sm:pb-12">
          <h2
            id="made"
            className="text-[clamp(2.5rem,7vw,6rem)] leading-[0.95] font-semibold tracking-[-0.05em]"
          >
            Made with Takumi
          </h2>
          <PauseButton className="-mr-3.5 shrink-0" />
        </div>
        <Made projects={showcaseProjects.slice(0, 16)} />
      </section>

      <footer className="px-5 py-10 sm:px-8 sm:py-14">
        <nav
          aria-label="Footer"
          className="flex flex-wrap gap-x-5 text-[0.9375rem] font-medium sm:gap-x-7"
        >
          {NEXT.map(([name, to]) => (
            <Link
              key={to}
              to={to}
              className="flex h-11 items-center text-muted-foreground hover:text-foreground"
            >
              {name}
            </Link>
          ))}
        </nav>
      </footer>
    </>
  );
}
