"use client";

import { useSearchContext } from "fumadocs-ui/contexts/search";
import { Languages, Moon, Search, Sun } from "lucide-react";
import { useTheme } from "next-themes";
import { type ReactNode, useRef } from "react";
import { preload } from "react-dom";
import { Link, useRouter } from "waku";
import geist from "../../src/fonts/geist-latin.woff2?url";
import { baseOptions } from "~/layout-config";
import { localeOf, localize, type Translation } from "~/lib/i18n";
import { cn } from "~/lib/utils";

const ENGLISH_LINKS = [
  ["Docs", "/docs"],
  ["Playground", "/playground"],
  ["Showcase", "/showcase"],
] as const;
/** A link or button drawn as an icon in the bar, and with its name in the phone menu. */
const ACTION =
  "flex h-11 cursor-pointer items-center gap-2 hover:text-primary max-sm:text-[1.0625rem] sm:w-11 sm:justify-center [&>svg]:size-5 sm:[&>svg]:size-[1.125rem]";

/** Every page but the docs: a line of links, and nothing around them. */
export function Site({
  children,
  lang,
  translations = [],
}: {
  children: ReactNode;
  lang?: string;
  translations?: Translation[];
}) {
  preload(geist, { as: "font", type: "font/woff2", crossOrigin: "anonymous" });
  const words = localeOf(lang);
  const links = [...ENGLISH_LINKS, [words.blog, localize(lang, "/blog")] as const];
  const { path } = useRouter();
  const { setOpenSearch } = useSearchContext();
  const { resolvedTheme, setTheme } = useTheme();
  const menu = useRef<HTMLDivElement>(null);

  return (
    <div className="site flex min-h-dvh flex-col font-sans">
      <a
        href="#content"
        className="sr-only focus:not-sr-only focus:fixed focus:top-2 focus:left-2 focus:z-50 focus:rounded-full focus:bg-foreground focus:px-4 focus:py-3 focus:font-medium focus:text-background"
      >
        {words.skip}
      </a>
      <header
        onBlur={({ currentTarget, relatedTarget }) => {
          if (relatedTarget && !currentTarget.contains(relatedTarget)) {
            menu.current?.hidePopover();
          }
        }}
        className="group flex h-14 shrink-0 items-center bg-background px-5 text-sm font-medium has-[:popover-open]:sticky has-[:popover-open]:top-0 has-[:popover-open]:z-40 sm:px-8 sm:text-[0.9375rem]"
      >
        <Link to="/" className="mr-auto shrink-0">
          <img src="/sticker.svg" alt="Takumi" width={530} height={210} className="h-9 w-auto" />
        </Link>
        <nav className="-mr-3 flex items-center">
          <div
            ref={menu}
            id="menu"
            popover="auto"
            onClick={() => menu.current?.hidePopover()}
            className="items-center max-sm:fixed max-sm:inset-x-0 max-sm:top-14 max-sm:bottom-0 max-sm:h-auto max-sm:w-auto max-sm:flex-col max-sm:items-stretch max-sm:gap-10 max-sm:overflow-y-auto max-sm:overscroll-contain max-sm:bg-background max-sm:px-5 max-sm:pt-8 max-sm:pb-[max(1.25rem,env(safe-area-inset-bottom))] max-sm:text-foreground max-sm:opacity-0 max-sm:transition-[opacity,display,overlay] max-sm:transition-discrete max-sm:duration-150 max-sm:ease-out max-sm:open:flex max-sm:open:opacity-100 max-sm:starting:open:opacity-0 sm:static sm:flex sm:size-auto sm:overflow-visible sm:bg-transparent sm:text-inherit"
          >
            <ul className="flex max-sm:flex-col sm:mr-5 sm:gap-7">
              {links.map(([name, to], index) => (
                <li
                  key={to}
                  style={{ transitionDelay: `${index * 35}ms` }}
                  className="max-sm:transition-[opacity,translate] max-sm:duration-300 max-sm:ease-out-strong max-sm:starting:opacity-0 max-sm:motion-safe:starting:translate-y-5"
                >
                  <Link
                    to={to}
                    aria-current={path === to || path.startsWith(`${to}/`) ? "page" : undefined}
                    className="block hover:text-primary aria-[current=page]:text-primary max-sm:py-1 max-sm:text-[clamp(3rem,15.5vw,6rem)] max-sm:leading-[1.08] max-sm:font-semibold max-sm:tracking-[-0.055em]"
                  >
                    {name}
                  </Link>
                </li>
              ))}
            </ul>
            <div className="flex max-sm:mt-auto max-sm:gap-6">
              {translations.map((translation) => {
                const { name } = localeOf(translation.lang);

                return (
                  <Link
                    key={translation.lang}
                    to={translation.url}
                    hrefLang={translation.lang}
                    lang={translation.lang}
                    title={name}
                    className={ACTION}
                  >
                    <Languages aria-hidden />
                    <span className="sm:sr-only">{name}</span>
                  </Link>
                );
              })}
              <a href={baseOptions.githubUrl} title="GitHub" className={ACTION}>
                <GitHubMark />
                <span className="sm:sr-only">GitHub</span>
              </a>
              <button
                type="button"
                aria-label={words.theme}
                title={words.theme}
                onClick={() => setTheme(resolvedTheme === "dark" ? "light" : "dark")}
                className={cn(
                  ACTION,
                  "max-sm:-mr-3 max-sm:ml-auto max-sm:w-11 max-sm:justify-center",
                )}
              >
                <Sun className="dark:hidden" aria-hidden />
                <Moon className="hidden dark:block" aria-hidden />
              </button>
            </div>
          </div>
          <button
            type="button"
            aria-label={words.search}
            title={words.search}
            onClick={() => setOpenSearch(true)}
            className="grid size-11 cursor-pointer place-items-center hover:text-primary"
          >
            <Search className="size-5 sm:size-[1.125rem]" aria-hidden />
          </button>
          <button
            type="button"
            aria-label={words.menu}
            popoverTarget="menu"
            className="grid size-11 cursor-pointer place-items-center *:col-start-1 *:row-start-1 *:h-0.5 *:w-5 *:bg-current *:transition-[translate,rotate] *:duration-200 *:ease-out-strong sm:hidden"
          >
            <span className="-translate-y-[0.21875rem] group-has-[:popover-open]:translate-y-0 group-has-[:popover-open]:rotate-45" />
            <span className="translate-y-[0.21875rem] group-has-[:popover-open]:translate-y-0 group-has-[:popover-open]:-rotate-45" />
          </button>
        </nav>
      </header>
      <main id="content" tabIndex={-1} className="flex flex-1 flex-col outline-none">
        {children}
      </main>
    </div>
  );
}

/** GitHub's mark, which lucide does not carry. <https://github.com/logos> */
function GitHubMark() {
  return (
    <svg viewBox="0 0 16 16" fill="currentColor" aria-hidden>
      <path d="M8 0C3.58 0 0 3.58 0 8c0 3.54 2.29 6.53 5.47 7.59.4.07.55-.17.55-.38 0-.19-.01-.82-.01-1.49-2.01.37-2.53-.49-2.69-.94-.09-.23-.48-.94-.82-1.13-.28-.15-.68-.52-.01-.53.63-.01 1.08.58 1.23.82.72 1.21 1.87.87 2.33.66.07-.52.28-.87.51-1.07-1.78-.2-3.64-.89-3.64-3.95 0-.87.31-1.59.82-2.15-.08-.2-.36-1.02.08-2.12 0 0 .67-.21 2.2.82.64-.18 1.32-.27 2-.27s1.36.09 2 .27c1.53-1.04 2.2-.82 2.2-.82.44 1.1.16 1.92.08 2.12.51.56.82 1.27.82 2.15 0 3.07-1.87 3.75-3.65 3.95.29.25.54.73.54 1.48 0 1.07-.01 1.93-.01 2.2 0 .21.15.46.55.38A8.01 8.01 0 0 0 16 8c0-4.42-3.58-8-8-8" />
    </svg>
  );
}
