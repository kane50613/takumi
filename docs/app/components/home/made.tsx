"use client";

import { useEffect, useRef, useState } from "react";
import type { Project } from "~/data/showcase";
import { Tile } from "../wall";
import { isPaused } from "./pause";
import "./made.css";

const BATCH = 8;
const HOLD = 6000;

function batchAt(projects: Project[], turn: number) {
  const start = (turn * BATCH) % projects.length;

  return projects.slice(start, start + BATCH);
}

/** One batch of projects at a time. The next batch pushes it up and out. */
export function Made({ projects }: { projects: Project[] }) {
  const wall = useRef<HTMLUListElement>(null);
  const [turn, setTurn] = useState(0);
  const before = turn > 0 ? batchAt(projects, turn - 1) : [];

  useEffect(() => {
    const list = wall.current;

    if (!list || matchMedia("(prefers-reduced-motion: reduce)").matches) {
      return;
    }

    let timer: ReturnType<typeof setInterval> | undefined;

    const change = async () => {
      // Nothing changes under a pointer or the keyboard.
      if (isPaused() || document.hidden || list.matches(":hover, :focus-within")) {
        return;
      }

      await Promise.allSettled(
        batchAt(projects, turn + 1).map(({ image }) =>
          Object.assign(new Image(), { src: image }).decode(),
        ),
      );
      setTurn(turn + 1);
    };

    const seen = new IntersectionObserver(([{ isIntersecting }]) => {
      clearInterval(timer);
      timer = isIntersecting ? setInterval(change, HOLD) : undefined;
    });

    seen.observe(list);

    return () => {
      seen.disconnect();
      clearInterval(timer);
    };
  }, [turn, projects]);

  return (
    <ul ref={wall} className="made grid grid-cols-2 lg:grid-cols-4">
      {batchAt(projects, turn).map((project, place) => (
        <li key={place} className="relative overflow-hidden">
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
  );
}
