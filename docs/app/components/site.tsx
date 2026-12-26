"use client";

import { useSearchContext } from "fumadocs-ui/contexts/search";
import { Moon, Sun } from "lucide-react";
import { useTheme } from "next-themes";
import type { ReactNode } from "react";
import { Link, useRouter } from "waku";
import { baseOptions } from "~/layout-config";
import { localeOf, localize, type Translation } from "~/lib/i18n";
import { cn } from "~/lib/utils";

const ENGLISH_LINKS = [
  ["Docs", "/docs"],
  ["Playground", "/playground"],
  ["Showcase", "/showcase"],
] as const;
const ITEM = "cursor-pointer hover:text-primary";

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
  const words = localeOf(lang);
  const links = [...ENGLISH_LINKS, [words.blog, localize(lang, "/blog")] as const];
  const { path } = useRouter();
  const { setOpenSearch } = useSearchContext();
  const { resolvedTheme, setTheme } = useTheme();

  return (
    <div className="site flex min-h-dvh flex-col font-sans">
      <a
        href="#content"
        className="sr-only focus:not-sr-only focus:fixed focus:top-2 focus:left-2 focus:z-50 focus:bg-foreground focus:px-4 focus:py-3 focus:font-medium focus:text-background"
      >
        {words.skip}
      </a>
      <header className="flex h-14 shrink-0 items-center gap-4 px-5 text-sm font-medium max-[25rem]:gap-2.5 max-[25rem]:px-3 max-[25rem]:text-xs sm:gap-7 sm:px-8 sm:text-[0.9375rem]">
        <Link to="/" className="mr-auto shrink-0">
          <img
            src="/sticker.svg"
            alt="Takumi"
            width={530}
            height={210}
            className="h-9 w-auto max-[25rem]:h-7"
          />
        </Link>
        {links.map(([name, to]) => (
          <Link
            key={to}
            to={to}
            aria-current={path === to || path.startsWith(`${to}/`) ? "page" : undefined}
            className={cn(ITEM, "aria-[current=page]:text-primary")}
          >
            {name}
          </Link>
        ))}
        {translations.map((translation) => (
          <Link
            key={translation.lang}
            to={translation.url}
            hrefLang={translation.lang}
            lang={translation.lang}
            className={ITEM}
          >
            {localeOf(translation.lang).name}
          </Link>
        ))}
        <button
          type="button"
          onClick={() => setOpenSearch(true)}
          className={cn(ITEM, "max-sm:hidden")}
        >
          {words.search}
        </button>
        <a href={baseOptions.githubUrl} className={cn(ITEM, "max-sm:hidden")}>
          GitHub
        </a>
        <button
          type="button"
          aria-label={words.theme}
          onClick={() => setTheme(resolvedTheme === "dark" ? "light" : "dark")}
          className={cn(ITEM, "-mx-3 grid size-11 place-items-center max-sm:hidden")}
        >
          <Sun className="size-[1.125rem] dark:hidden" aria-hidden />
          <Moon className="hidden size-[1.125rem] dark:block" aria-hidden />
        </button>
      </header>
      <main id="content" tabIndex={-1} className="flex flex-1 flex-col outline-none">
        {children}
      </main>
    </div>
  );
}
