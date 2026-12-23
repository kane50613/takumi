"use client";

import { type PointerEvent, useCallback, useEffect, useRef, useState } from "react";
import type { Reply, Request } from "./worker";
import MarkWorker from "./worker?worker";

type Size = { width: number; height: number };

/** The shapes the frame takes by itself, as the files people make. */
const shapes: (Size & { file: string })[] = [
  { width: 1200, height: 630, file: "share.png" },
  { width: 794, height: 1123, file: "a4.pdf" },
  { width: 1500, height: 500, file: "banner.webp" },
  { width: 1080, height: 1080, file: "square.png" },
  { width: 520, height: 1300, file: "story.webp" },
];
const FIRST = shapes[0] ?? { width: 1200, height: 630, file: "share.png" };
const HOLD = 1500;
const MOVE = 900;

const ease = (t: number) => (t < 0.5 ? 16 * t ** 5 : 1 - (-2 * t + 2) ** 5 / 2);

/** `shape` as large as `room` lets it be. */
function fit(shape: Size, room: Size): Size {
  const scale = Math.min(room.width / shape.width, room.height / shape.height);

  return { width: shape.width * scale, height: shape.height * scale };
}

/** A frame that changes shape while Takumi draws the mark again for each one, until someone takes hold of it. */
export function Stage() {
  const stage = useRef<HTMLDivElement>(null);
  const frame = useRef<HTMLDivElement>(null);
  const canvas = useRef<HTMLCanvasElement>(null);
  const worker = useRef<Worker>(undefined);
  const size = useRef<Size>(undefined);
  const drawing = useRef(false);
  const next = useRef<Size>(undefined);
  const held = useRef(false);
  const [label, setLabel] = useState({
    width: FIRST.width,
    height: FIRST.height,
    file: FIRST.file,
  });
  const [live, setLive] = useState(false);

  const room = useCallback((): Size => {
    const box = stage.current?.getBoundingClientRect();

    return { width: (box?.width ?? 0) * 0.92, height: (box?.height ?? 0) * 0.9 };
  }, []);

  const request = useCallback(({ width, height }: Size) => {
    if (drawing.current) {
      next.current = { width, height };
      return;
    }

    drawing.current = true;
    next.current = undefined;
    worker.current?.postMessage({
      width: Math.max(1, Math.round(width * devicePixelRatio)),
      height: Math.max(1, Math.round(height * devicePixelRatio)),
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
      setLabel({
        width: Math.round(size.current.width * 2),
        height: Math.round(size.current.height * 2),
        file: "takumi.png",
      });
      request(size.current);
    },
    [request, room],
  );

  useEffect(() => {
    const made = new MarkWorker();

    worker.current = made;
    made.addEventListener("message", ({ data }: MessageEvent<Reply>) => {
      if ("file" in data) {
        const link = document.createElement("a");
        const url = URL.createObjectURL(data.body);

        link.href = url;
        link.download = data.file;
        link.click();
        setTimeout(() => URL.revokeObjectURL(url), 10_000);
        return;
      }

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

      if (next.current) {
        request(next.current);
      }
    });

    size.current = fit(FIRST, room());
    request(size.current);

    const still = matchMedia("(prefers-reduced-motion: reduce)").matches;
    let shape = 0;
    let since = performance.now();
    let from = size.current;
    let tick = 0;

    const step = (now: number) => {
      tick = requestAnimationFrame(step);

      if (held.current || still || document.hidden) {
        return;
      }

      const elapsed = now - since;
      const to = shapes[(shape + 1) % shapes.length];

      if (!to || elapsed < HOLD) {
        return;
      }

      const target = fit(to, room());
      const at = ease(Math.min(1, (elapsed - HOLD) / MOVE));

      size.current = {
        width: from.width + (target.width - from.width) * at,
        height: from.height + (target.height - from.height) * at,
      };
      request(size.current);

      if (at >= 0.5) {
        setLabel(to);
      }

      if (at === 1) {
        shape = (shape + 1) % shapes.length;
        since = now;
        from = size.current;
      }
    };

    tick = requestAnimationFrame(step);

    const resized = new ResizeObserver(() => {
      if (held.current) {
        resize(size.current ?? FIRST);
        return;
      }

      size.current = fit(shapes[shape] ?? FIRST, room());
      from = size.current;
      request(size.current);
    });

    if (stage.current) {
      resized.observe(stage.current);
    }

    return () => {
      resized.disconnect();
      cancelAnimationFrame(tick);
      made.terminate();
      drawing.current = false;
    };
  }, [request, resize, room]);

  const grab = (event: PointerEvent<HTMLButtonElement>) => {
    const start = size.current;
    const { clientX, clientY, currentTarget, pointerId } = event;

    if (!start) {
      return;
    }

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
    <div className="flex min-h-0 flex-1 flex-col">
      <div ref={stage} className="relative grid min-h-0 flex-1 place-items-center">
        <div
          ref={frame}
          className="relative aspect-[1200/630] w-[min(92%,calc((100svh-16rem)*1.9))] bg-[#ff3d14]"
        >
          {!live && (
            <img
              src="/home/mark.png"
              alt=""
              width={1200}
              height={630}
              className="absolute inset-0 size-full"
            />
          )}
          <canvas
            ref={canvas}
            role="img"
            aria-label="The word Takumi in six letters built from CSS boxes"
            className="absolute inset-0 size-full"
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

              if (now && by) {
                event.preventDefault();
                resize({ width: now.width + (by[0] ?? 0), height: now.height + (by[1] ?? 0) });
              }
            }}
            className="absolute -right-5 -bottom-5 grid size-10 cursor-nwse-resize touch-none place-items-center outline-none"
          >
            <span className="size-4 border-2 border-foreground bg-background transition-transform duration-150 [button:hover>&]:scale-150 [button:focus-visible>&]:scale-150 [button:focus-visible>&]:bg-primary" />
          </button>
        </div>
      </div>
      <p className="flex justify-center gap-5 pb-5 text-sm tabular-nums">
        <span className="text-muted-foreground">
          {label.width} × {label.height}
        </span>
        <button
          type="button"
          aria-label={`Save ${label.file}`}
          onClick={() => worker.current?.postMessage(label satisfies Request)}
          className="cursor-pointer font-medium underline underline-offset-4 hover:text-primary"
        >
          {label.file}
        </button>
      </p>
    </div>
  );
}
