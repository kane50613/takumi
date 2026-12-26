"use client";

import type { TOCItemType } from "fumadocs-core/toc";
import { TOCProvider, TOCScrollArea } from "fumadocs-ui/components/toc";
import { TOCItem, TOCItems } from "fumadocs-ui/components/toc/default";

/** The headings of a post, with those on the screen marked. */
export function Contents({ toc, label }: { toc: TOCItemType[]; label: string }) {
  return (
    <TOCProvider toc={toc}>
      <nav aria-label={label} className="flex max-h-[calc(100dvh-5rem)] flex-col">
        <TOCScrollArea>
          <TOCItems>
            {toc.map((item) => (
              <TOCItem key={item.url} item={item} />
            ))}
          </TOCItems>
        </TOCScrollArea>
      </nav>
    </TOCProvider>
  );
}
