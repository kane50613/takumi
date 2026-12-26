"use client";

import { Pause, Play } from "lucide-react";
import { useSyncExternalStore } from "react";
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

/** Stops everything on the home page that moves by itself. */
export function PauseButton({ className }: { className?: string }) {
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
      <Icon className="size-4 fill-current" aria-hidden />
    </button>
  );
}
