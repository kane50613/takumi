import { Link } from "waku";
import { showcaseProjects } from "~/data/showcase";
import { baseOptions } from "~/layout-config";
import { InstallCommand } from "./install";
import { Made } from "./made";
import { Panels } from "./panels";
import { PauseButton, Ring } from "./pause";
import { Stage } from "./stage";

const NEXT = [
  ["Docs", "/docs"],
  ["Playground", "/playground"],
  ["Showcase", "/showcase"],
  ["Blog", "/blog"],
  ["GitHub", baseOptions.githubUrl],
] as const;

function GetStarted() {
  return (
    <Link
      to="/docs"
      className="inline-flex h-12 items-center justify-center rounded-full bg-foreground px-7 font-medium text-background outline-offset-4 transition-opacity duration-150 hover:opacity-80 focus-visible:outline-2"
    >
      Get started
    </Link>
  );
}

export function Home() {
  return (
    <>
      <section className="flex h-[calc(100svh-3.5rem)] min-h-[34rem] max-sm:h-[calc(88svh-3.5rem)] flex-col">
        <Stage />
        <div className="flex flex-wrap items-end justify-between gap-x-10 gap-y-3 px-5 pb-6 sm:px-8 sm:pb-8">
          <div className="flex items-center gap-5 max-[52rem]:w-full max-[52rem]:justify-between">
            <h1 className="max-w-[22rem] text-[1.375rem] leading-[1.25] font-medium tracking-[-0.02em] sm:text-[1.625rem]">
              JSX and CSS to images and PDFs. No browser.
            </h1>
            <PauseButton className="shrink-0">
              <Ring style={{ strokeDashoffset: "calc(1 - var(--turn, 0))" }} />
            </PauseButton>
          </div>
          <div className="flex flex-wrap items-center justify-between gap-x-3 gap-y-2 whitespace-nowrap max-[52rem]:w-full">
            <InstallCommand className="bg-muted hover:bg-foreground/10" />
            <GetStarted />
          </div>
        </div>
      </section>

      <section aria-labelledby="made">
        <Made projects={showcaseProjects.slice(0, 24)} />
      </section>

      <Panels />

      <section aria-labelledby="start" className="start panel text-(--ink)">
        <div aria-hidden>
          <i className="absolute bottom-0 left-1/2 aspect-[2/1] w-[min(96cqw,96cqh)] -translate-x-1/2 rounded-t-full bg-(--sun)" />
          <i className="absolute bottom-0 left-1/2 aspect-[2/1] w-[min(64cqw,64cqh)] -translate-x-1/2 rounded-t-full bg-(--day)" />
          <i className="absolute bottom-0 left-1/2 aspect-[2/1] w-[min(32cqw,32cqh)] -translate-x-1/2 rounded-t-full bg-(--night)" />
        </div>
        <div className="relative flex flex-col items-center gap-8 px-5 pt-[12cqh] text-center sm:gap-10">
          <h2
            id="start"
            className="text-[clamp(3rem,9cqw,8.5rem)] leading-[0.9] font-semibold tracking-[-0.055em] text-balance"
          >
            Make your first image
          </h2>
          <div className="flex flex-wrap justify-center gap-3 whitespace-nowrap">
            <InstallCommand className="bg-(--paper) hover:text-primary" />
            <GetStarted />
          </div>
        </div>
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
