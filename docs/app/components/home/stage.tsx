"use client";

import { type PointerEvent, useCallback, useEffect, useRef, useState } from "react";
import { columnsFor } from "../mark";
import type { Reply, Request } from "./worker";
import MarkWorker from "./worker?worker";
import { isPaused } from "./pause";

type Size = { width: number; height: number };

const FIRST: Size = { width: 1200, height: 630 };
/** The shapes the frame takes by itself: a share image, a page, a banner, a square, and a story. */
const shapes = [
  FIRST,
  { width: 794, height: 1123 },
  { width: 1500, height: 500 },
  { width: 1080, height: 1080 },
  { width: 520, height: 1300 },
];
const HOLD = 2600;
const MOVE = 1800;
/** How fast the letters flow into new rows, as the frequency of a spring that does not bounce. */
const FLOW = 0.006;

const ease = (t: number) => (t < 0.5 ? 4 * t ** 3 : 1 - (2 - 2 * t) ** 3 / 2);

/** `shape` as large as `room` lets it be. */
function fit(shape: Size, room: Size): Size {
  const scale = Math.min(room.width / shape.width, room.height / shape.height);

  return { width: shape.width * scale, height: shape.height * scale };
}

/**
 * A frame that changes shape while Takumi draws the mark again for each one, until someone takes hold of it.
 * The element around it gets `--turn`, which goes from 0 to 1 between two shapes.
 */
export function Stage() {
  const stage = useRef<HTMLDivElement>(null);
  const frame = useRef<HTMLDivElement>(null);
  const canvas = useRef<HTMLCanvasElement>(null);
  const worker = useRef<Worker>(undefined);
  const size = useRef<Size>(FIRST);
  const columns = useRef(columnsFor(FIRST));
  const drawing = useRef(false);
  const stale = useRef(false);
  const held = useRef(false);
  const [live, setLive] = useState(false);

  const room = useCallback((): Size => {
    const box = stage.current?.getBoundingClientRect();

    return { width: (box?.width ?? 0) * 0.92, height: (box?.height ?? 0) * 0.9 };
  }, []);

  /** Draws the frame as it is now, or once the drawing under way is done. */
  const draw = useCallback(() => {
    stale.current = drawing.current;

    if (drawing.current) {
      return;
    }

    drawing.current = true;
    worker.current?.postMessage({
      width: Math.max(1, Math.round(size.current.width * devicePixelRatio)),
      height: Math.max(1, Math.round(size.current.height * devicePixelRatio)),
      columns: columns.current,
    } satisfies Request);
  }, []);

  const resize = useCallback(
    (wanted: Size) => {
      const most = room();

      held.current = true;
      size.current = {
        width: Math.min(most.width, Math.max(72, wanted.width)),
        height: Math.min(most.height, Math.max(72, wanted.height)),
      };
      draw();
    },
    [draw, room],
  );

  useEffect(() => {
    const made = new MarkWorker();

    worker.current = made;
    made.addEventListener("message", ({ data }: MessageEvent<Reply>) => {
      const target = canvas.current;
      const box = frame.current;

      drawing.current = false;

      if ("error" in data) {
        console.error(data.error);
      } else if (target && box) {
        // The frame takes the size of the drawing it shows, so the two never disagree.
        box.style.width = `${data.width / devicePixelRatio}px`;
        box.style.height = `${data.height / devicePixelRatio}px`;
        target.width = data.width;
        target.height = data.height;
        target
          .getContext("2d")
          ?.putImageData(
            new ImageData(new Uint8ClampedArray(data.pixels), data.width, data.height),
            0,
            0,
          );
        setLive(true);
      }

      if (stale.current) {
        draw();
      }
    });

    size.current = fit(FIRST, room());
    draw();

    const section = stage.current?.parentElement;
    const still = matchMedia("(prefers-reduced-motion: reduce)").matches;
    let shape = 0;
    let since = performance.now();
    let before = since;
    let from = size.current;
    let speed = 0;
    let tick = 0;

    /** Moves the frame toward its next shape, and says whether it moved. */
    const morph = (now: number): boolean => {
      if (isPaused()) {
        since += now - before;
      }

      const elapsed = now - since - HOLD;

      if (held.current || still || isPaused() || elapsed < 0) {
        return false;
      }

      const target = fit(shapes[(shape + 1) % shapes.length], room());
      const at = ease(Math.min(1, elapsed / MOVE));

      size.current = {
        width: from.width + (target.width - from.width) * at,
        height: from.height + (target.height - from.height) * at,
      };

      if (at === 1) {
        shape = (shape + 1) % shapes.length;
        since = now;
        from = size.current;
      }

      return true;
    };

    /** Lets the letters flow toward the rows that suit the frame, and says whether they moved. */
    const flow = (passed: number): boolean => {
      const goal = columnsFor(size.current);

      if (columns.current === goal) {
        return false;
      }

      // The count changes by ratio, so 6 to 3 takes as long as 2 to 1.
      const gap = Math.log2(columns.current / goal);
      const push = speed + FLOW * gap;
      const decay = Math.exp(-FLOW * passed);
      const left = (gap + push * passed) * decay;

      speed = (speed - FLOW * push * passed) * decay;

      if (still || (Math.abs(left) < 0.002 && Math.abs(speed) < 0.00002)) {
        columns.current = goal;
        speed = 0;
      } else {
        columns.current = goal * 2 ** left;
      }

      return true;
    };

    const step = (now: number) => {
      tick = requestAnimationFrame(step);

      const passed = Math.min(now - before, 50);
      const morphed = morph(now);
      // A paused picture still follows the hand that resizes it.
      const flowed = (held.current || !isPaused()) && flow(passed);

      before = now;
      section?.style.setProperty(
        "--turn",
        `${held.current ? 0 : Math.min(1, (now - since) / (HOLD + MOVE))}`,
      );

      if (flowed || morphed) {
        draw();
      }
    };

    // Drawing goes on only in view, so that it takes no time from scrolling the rest of the page.
    const seen = new IntersectionObserver(([{ isIntersecting }]) => {
      cancelAnimationFrame(tick);

      if (isIntersecting) {
        const now = performance.now();

        since += now - before;
        before = now;
        tick = requestAnimationFrame(step);
      }
    });

    const resized = new ResizeObserver(() => {
      if (held.current) {
        resize(size.current);
        return;
      }

      size.current = fit(shapes[shape], room());
      from = size.current;
      draw();
    });

    if (stage.current) {
      resized.observe(stage.current);
      seen.observe(stage.current);
    }

    return () => {
      resized.disconnect();
      seen.disconnect();
      cancelAnimationFrame(tick);
      made.terminate();
      drawing.current = false;
    };
  }, [draw, resize, room]);

  const grab = (event: PointerEvent<HTMLButtonElement>) => {
    const start = size.current;
    const { clientX, clientY, currentTarget, pointerId } = event;

    currentTarget.setPointerCapture(pointerId);
    resize(start);

    // The frame stays centered, so it grows by twice what the pointer moves.
    const move = (to: globalThis.PointerEvent) =>
      resize({
        width: start.width + (to.clientX - clientX) * 2,
        height: start.height + (to.clientY - clientY) * 2,
      });

    currentTarget.addEventListener("pointermove", move);
    currentTarget.addEventListener(
      "lostpointercapture",
      () => currentTarget.removeEventListener("pointermove", move),
      { once: true },
    );
  };

  return (
    <div ref={stage} className="relative min-h-0 flex-1 overflow-x-clip">
      {/* Centered by a transform, so a frame that changes shape counts as no layout shift. */}
      <div
        ref={frame}
        className="absolute top-1/2 left-1/2 aspect-[1200/630] w-[min(92%,calc((100svh-16rem)*1.9))] -translate-x-1/2 -translate-y-1/2"
      >
        {!live && (
          <img
            src="/home/mark.webp"
            alt=""
            fetchPriority="high"
            width={1200}
            height={630}
            className="absolute inset-0 size-full rounded-4xl bg-[#ff6038]"
          />
        )}
        <canvas
          ref={canvas}
          role="img"
          aria-label="The word Takumi in six letters built from CSS boxes"
          className="absolute inset-0 size-full rounded-4xl"
        />
        <button
          type="button"
          aria-label="Resize the picture. Drag, or use the arrow keys."
          onPointerDown={grab}
          onKeyDown={(event) => {
            const now = size.current;
            const by = {
              ArrowRight: [40, 0],
              ArrowLeft: [-40, 0],
              ArrowDown: [0, 40],
              ArrowUp: [0, -40],
            }[event.key];

            if (by) {
              event.preventDefault();
              resize({ width: now.width + (by[0] ?? 0), height: now.height + (by[1] ?? 0) });
            }
          }}
          className="absolute -right-5 -bottom-5 grid size-10 cursor-nwse-resize touch-none place-items-center outline-none"
        >
          <span className="size-4 rounded-full border-2 border-foreground bg-background transition-transform duration-150 [button:hover>&]:scale-150 [button:focus-visible>&]:scale-150 [button:focus-visible>&]:bg-foreground" />
        </button>
      </div>
    </div>
  );
}
