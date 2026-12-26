"use client";

import { AnchorProvider, TOCItem, type TOCItemType } from "fumadocs-core/toc";

/** The headings of a post, with the one being read marked. */
export function Contents({ toc, label }: { toc: TOCItemType[]; label: string }) {
  return (
    <AnchorProvider toc={toc} single>
      <nav aria-label={label} className="mt-8 max-lg:hidden">
        <ul className="grid gap-2.5 text-sm leading-snug text-muted-foreground">
          {toc.map(({ url, title, depth }) => (
            <li key={url} className={depth > 2 ? "pl-3" : undefined}>
              <TOCItem
                href={url}
                className="hover:text-foreground data-[active=true]:font-medium data-[active=true]:text-primary"
              >
                {title}
              </TOCItem>
            </li>
          ))}
        </ul>
      </nav>
    </AnchorProvider>
  );
}
