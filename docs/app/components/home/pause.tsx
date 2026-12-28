"use client";

import { Pause, Play } from "lucide-react";
import { type ComponentProps, type ReactNode, useSyncExternalStore } from "react";
import { cn } from "~/lib/utils";

const watchers = new Set<() => void>();
let paused = false;

export function isPaused(): boolean {
  return paused;
}

function toggle() {
  paused = !paused;
  document.documentElement.toggleAttribute("data-paused", paused);

  for (const changed of watchers) {
    changed();
  }
}

function watch(changed: () => void) {
  watchers.add(changed);

  return () => watchers.delete(changed);
}

/** Stops everything on the home page that moves by itself. A `Ring` inside shows when the next change comes. */
export function PauseButton({ className, children }: { className?: string; children?: ReactNode }) {
  const isStill = useSyncExternalStore(watch, isPaused, () => false);
  const Icon = isStill ? Play : Pause;

  return (
    <button
      type="button"
      aria-label={isStill ? "Play animations" : "Pause animations"}
      onClick={toggle}
      className={cn(
        "grid size-11 cursor-pointer place-items-center hover:text-primary focus-visible:outline-2 motion-reduce:hidden",
        className,
      )}
    >
      {children}
      <Icon className="col-start-1 row-start-1 size-4 fill-current" aria-hidden />
    </button>
  );
}

/** A circle that is drawn from the top as its `strokeDashoffset` goes from 1 to 0. */
export function Ring(props: ComponentProps<"circle">) {
  return (
    <svg
      viewBox="0 0 44 44"
      className="col-start-1 row-start-1 size-11 -rotate-90 fill-none stroke-current stroke-2"
      aria-hidden
    >
      <circle cx={22} cy={22} r={20} className="opacity-20" />
      <circle
        cx={22}
        cy={22}
        r={20}
        pathLength={1}
        strokeDasharray={1}
        strokeDashoffset={1}
        {...props}
      />
    </svg>
  );
}
