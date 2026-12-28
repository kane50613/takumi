"use client";

import { useEffect, useRef, useState } from "react";
import type { Project } from "~/data/showcase";
import { Tile } from "../wall";
import { PauseButton, Ring } from "./pause";
import "./made.css";

const BATCH = 8;

/** One batch of projects at a time. When the ring beside the heading is full, the next batch pushes it up and out. */
export function Made({ projects }: { projects: Project[] }) {
  const made = useRef<HTMLDivElement>(null);
  const [turn, setTurn] = useState(0);
  const [isSeen, setIsSeen] = useState(false);
  const [loaded, setLoaded] = useState(0);
  const batches = Math.ceil(projects.length / BATCH);
  const batchAt = (at: number) =>
    projects.slice((at % batches) * BATCH, ((at % batches) + 1) * BATCH);
  const now = batchAt(turn);
  const before = turn > 0 ? batchAt(turn - 1) : [];
  const next = batchAt(turn + 1);

  useEffect(() => {
    if (!made.current) {
      return;
    }

    const watch = new IntersectionObserver(([{ isIntersecting }]) => setIsSeen(isIntersecting));

    watch.observe(made.current);

    return () => watch.disconnect();
  }, []);

  useEffect(() => {
    if (isSeen) {
      Promise.allSettled(
        next.map(({ image }) => Object.assign(new Image(), { src: image }).decode()),
      ).then(() => setLoaded(turn + 1));
    }
  }, [isSeen, turn]);

  return (
    <div ref={made} className="made" data-ready={(isSeen && loaded > turn) || undefined}>
      <div className="flex items-center gap-5 px-5 pt-20 pb-8 max-sm:justify-between sm:gap-8 sm:px-8 sm:pt-28 sm:pb-12">
        <h2
          id="made"
          className="text-[clamp(2.5rem,7vw,6rem)] leading-[0.95] font-semibold tracking-[-0.05em]"
        >
          Made with Takumi
        </h2>
        <PauseButton className="shrink-0">
          <Ring key={turn} className="fill" onAnimationEnd={() => setTurn(turn + 1)} />
        </PauseButton>
      </div>
      <ul className="grid grid-cols-2 gap-2 px-3 sm:gap-3 lg:grid-cols-4">
        {now.map((project, place) => (
          <li key={place} className="relative overflow-hidden rounded-xl sm:rounded-3xl">
            {before[place] && (
              <img
                key={before[place].url}
                src={before[place].image}
                alt=""
                className="leaving absolute inset-0 size-full"
              />
            )}
            <Tile key={project.url} project={project} className={before[place] && "arriving"} />
          </li>
        ))}
      </ul>
    </div>
  );
}
