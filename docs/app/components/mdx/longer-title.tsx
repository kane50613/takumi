"use client";

import { useState } from "react";
import { cn } from "~/lib/utils";

const TITLES = [
  ["Short", "Moving forty million rows"],
  ["Longer", "How we moved forty million rows in one night"],
  ["Longest", "What we learned moving forty million rows without a maintenance window"],
] as const;

/** One share card with three titles, laid out by the reader's own browser. */
export function LongerTitle() {
  const [title, setTitle] = useState<string>(TITLES[0][1]);

  return (
    <figure>
      <div className="@container">
        <div className="flex aspect-40/21 flex-col justify-between overflow-hidden bg-[#111] p-[6cqw] text-white">
          <p className="m-0! shrink-0 text-[9.33cqw] leading-[1.05] font-bold tracking-[-0.04em] text-wrap!">
            {title}
          </p>
          <p className="m-0! flex shrink-0 justify-between text-[2.67cqw] leading-normal text-[#ff6038]">
            <span>Lin Yi-Chun</span>
            <span>12 min read</span>
          </p>
        </div>
      </div>
      <div className="mt-3 flex flex-wrap items-center justify-between gap-x-6 gap-y-2">
        <div role="group" aria-label="Title" className="flex gap-1">
          {TITLES.map(([name, text]) => (
            <button
              key={name}
              type="button"
              aria-pressed={text === title}
              onClick={() => setTitle(text)}
              className={cn(
                "h-9 cursor-pointer px-3.5 text-sm font-medium outline-offset-2 focus-visible:outline-2",
                text === title ? "bg-foreground text-background" : "hover:text-primary",
              )}
            >
              {name}
            </button>
          ))}
        </div>
        <code className="border-0! bg-transparent! text-sm text-muted-foreground">exit 0</code>
      </div>
    </figure>
  );
}
