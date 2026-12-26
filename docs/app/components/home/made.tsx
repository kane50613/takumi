"use client";

import { useEffect, useRef, useState } from "react";
import type { Project } from "~/data/showcase";
import { Tile } from "../wall";
import { isPaused } from "./pause";
import "./made.css";

/** The places in the order they change, so that two neighbors never change in a row. */
const TURNS = [0, 6, 3, 5, 1, 7, 2, 4];
const HOLD = 2800;

interface Place {
  now: Project;
  /** What the place showed until the last change. */
  before?: Project;
}

/** Eight projects at a time. One place after another moves on to the next project. */
export function Made({ projects }: { projects: Project[] }) {
  const wall = useRef<HTMLUListElement>(null);
  const [places, setPlaces] = useState<Place[]>(() =>
    TURNS.map((_, place) => ({ now: projects[TURNS.indexOf(place)] })),
  );

  useEffect(() => {
    const list = wall.current;

    if (!list || matchMedia("(prefers-reduced-motion: reduce)").matches) {
      return;
    }

    let turn = 0;
    let timer: ReturnType<typeof setInterval> | undefined;

    const change = async () => {
      // Nothing changes under a pointer or the keyboard.
      if (isPaused() || document.hidden || list.matches(":hover, :focus-within")) {
        return;
      }

      const place = TURNS[turn % TURNS.length];
      const next = projects[(TURNS.length + turn) % projects.length];
      const image = new Image();

      image.src = next.image;
      turn += 1;
      await image.decode().catch(() => undefined);
      setPlaces((places) =>
        places.map((shown, index) => (index === place ? { now: next, before: shown.now } : shown)),
      );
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
  }, [projects]);

  return (
    <ul ref={wall} className="made grid grid-cols-2 lg:grid-cols-4">
      {places.map(({ now, before }, place) => (
        <li
          key={place}
          className="relative bg-cover"
          style={{ backgroundImage: before && `url(${before.image})` }}
        >
          <Tile key={now.url} project={now} className="tile" />
        </li>
      ))}
    </ul>
  );
}
