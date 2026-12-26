import type { CSSProperties, ReactNode } from "react";
import { Link } from "waku";
import { cn } from "~/lib/utils";
import { type Colors, Letter, Tiles } from "../mark";
import { Dive } from "./dive";
import { PauseButton } from "./pause";
import "./panels.css";

const red = "#ff3d14";
const ink = "#0e0e0e";
const pink = "#ffc4dc";
const white = "#ffffff";

/** How far a part travels while its panel comes in, in percent of the panel, and how far it turns. */
type Path = { x?: number; y?: number; turn?: number };
type Vars = CSSProperties & Record<`--${string}`, string | number>;

function Drift({
  x = 0,
  y = 0,
  turn = 0,
  className,
  children,
}: Path & { className?: string; children?: ReactNode }) {
  const path: Vars = { "--x": x, "--y": y, "--turn": turn };

  return (
    <div className={cn("drift absolute", className)} style={path}>
      {children}
    </div>
  );
}

/** A share image, 1200 by 630. */
function Card({
  title,
  className,
  children,
}: {
  title: string;
  className: string;
  children: ReactNode;
}) {
  return (
    <div className={cn("@container relative aspect-[1200/630] overflow-hidden", className)}>
      <p className="absolute top-[8cqw] left-[6cqw] w-[44cqw] text-[8cqw] leading-[0.95] font-semibold tracking-[-0.045em]">
        {title}
      </p>
      {children}
    </div>
  );
}

const CARD = "w-[min(88cqw,80cqh)]";

function ShareImages() {
  return (
    <>
      <Drift x={10} y={62} className="top-[15cqh] -right-[24cqw] sm:-right-[12cqw]">
        <Card title="Release 2.0" className={cn(CARD, "bg-[#0e0e0e] text-white")}>
          <div className="absolute inset-y-0 right-0 grid aspect-square grid-cols-2">
            <i className="rounded-tl-full bg-white" />
            <i className="rounded-br-full bg-[#ffc4dc]" />
            <i className="rounded-tr-full bg-[#ffc4dc]" />
            <i className="rounded-bl-full bg-white" />
          </div>
        </Card>
      </Drift>
      <Drift x={-14} y={84} className="top-[68cqh] left-0 sm:top-[60cqh]">
        <Card title="Kyoto in May" className={cn(CARD, "bg-white text-[#0e0e0e]")}>
          <i className="absolute top-[11cqw] right-[7cqw] size-[34cqw] rounded-full bg-[#ff3d14]" />
          <i className="absolute right-0 bottom-0 h-[14cqw] w-[52cqw] rounded-tl-full bg-[#0e0e0e]" />
          <i className="absolute right-0 bottom-0 h-[7cqw] w-[36cqw] rounded-tl-full bg-[#ffc4dc]" />
        </Card>
      </Drift>
      <Drift y={90} className="top-[41cqh] left-[6cqw] sm:top-[36cqh] sm:left-[18cqw]">
        <Card title="The slow web, quickly" className={cn(CARD, "bg-[#ffc4dc] text-[#0e0e0e]")}>
          <i className="absolute right-0 bottom-0 h-[50cqw] w-[46cqw] rounded-t-full bg-[#0e0e0e]" />
          <i className="absolute right-[7cqw] bottom-0 h-[36cqw] w-[32cqw] rounded-t-full bg-white" />
          <i className="absolute right-[14cqw] bottom-0 h-[22cqw] w-[18cqw] rounded-t-full bg-[#ff3d14]" />
        </Card>
      </Drift>
    </>
  );
}

const HOPPING = [
  { letter: "I", ink: pink, className: "right-[calc(50cqw+var(--width)/2)]", at: 0 },
  { letter: "A", ink: pink, className: "left-[calc(50cqw+var(--width)/2)]", at: 1 },
  { letter: "U", ink: red, className: "left-[calc(50cqw+var(--width)*1.5)]", at: 0 },
  { letter: "K", ink, className: "right-[calc(50cqw+var(--width)*1.5)]", at: 1 },
];

/** The ball lands on the T at every beat, and the letters beside it hop in turn. */
function Animations() {
  const size: Vars = {
    "--width": "min(88cqw, 80cqh)",
    "--height": "62cqh",
    "--ball": "min(20cqw, 13cqh)",
    "--beat": "0.62s",
  };

  return (
    <div style={size}>
      {HOPPING.map(({ letter, ink: fill, className, at }) => {
        const beat: Vars = { "--at": at };

        return (
          <div
            key={letter}
            className={cn("hop absolute bottom-0 h-(--height) w-(--width)", className)}
            style={beat}
          >
            <Letter paper={white} ink={fill}>
              {letter}
            </Letter>
          </div>
        );
      })}
      <div className="absolute bottom-0 left-[calc(50cqw-var(--width)/2)] h-(--height) w-(--width)">
        <Letter paper={white} ink={ink}>
          T
        </Letter>
      </div>
      <i className="ball absolute bottom-(--height) left-[calc(50cqw-var(--ball)/2)] size-(--ball) rounded-full bg-[#ff3d14]" />
    </div>
  );
}

/** An A4 page. */
function Page({ className, children }: { className?: string; children: ReactNode }) {
  return (
    <div
      className={cn(
        "@container relative aspect-[210/297] w-[min(78cqw,50cqh)] overflow-hidden",
        className,
      )}
    >
      {children}
    </div>
  );
}

const ROWS = [
  ["Signage audit", "€2,160"],
  ["Pictogram set", "€2,880"],
  ["Terminal maps", "€3,400"],
  ["Style guide", "€1,700"],
];

function Pdfs() {
  return (
    <>
      <Drift
        x={-30}
        y={44}
        turn={-16}
        className="top-[30cqh] -left-[24cqw] sm:left-[calc(50cqw-74cqh)]"
      >
        <Page className="bg-[#ff3d14] text-[#0e0e0e]">
          <p className="absolute top-[9cqw] left-[8cqw] text-[17cqw] leading-[0.9] font-semibold tracking-[-0.05em]">
            Annual report
          </p>
          <i className="absolute bottom-0 left-0 h-[64cqw] w-[50cqw] rounded-t-full bg-white" />
          <i className="absolute right-0 bottom-0 h-[86cqw] w-[50cqw] rounded-t-full bg-[#ffc4dc]" />
        </Page>
      </Drift>
      <div className="absolute top-[60cqh] right-[2cqw] max-sm:z-10 sm:top-[34cqh] sm:right-[calc(50cqw-74cqh)]">
        <Page className="bg-[#ffc4dc] text-[#0e0e0e]">
          <ol className="absolute inset-x-[8cqw] top-[7cqw] max-sm:hidden text-[11cqw] leading-[1.25] font-semibold tracking-[-0.04em]">
            {[
              ["Type", 4],
              ["Color", 18],
              ["Grid", 32],
              ["Print", 57],
            ].map(([name, page]) => (
              <li key={name} className="flex justify-between">
                {name} <span>{page}</span>
              </li>
            ))}
          </ol>
        </Page>
      </div>
      <Drift y={64} className="top-[13cqh] left-[calc(50cqw-min(39cqw,25cqh))] sm:top-[26cqh]">
        <Page className="bg-white text-[#0e0e0e]">
          <div className="absolute top-[8cqw] left-[8cqw] size-[17cqw] overflow-hidden bg-[#ff3d14]">
            <Letter paper={red} ink={ink}>
              K
            </Letter>
          </div>
          <p className="absolute top-[36cqw] left-[8cqw] text-[19cqw] leading-none font-semibold tracking-[-0.055em]">
            €10,140
          </p>
          <ul className="absolute inset-x-[8cqw] top-[68cqw] flex flex-col gap-[3.5cqw] text-[5.2cqw] font-medium">
            {ROWS.map(([name, amount]) => (
              <li key={name} className="flex justify-between">
                {name} <span className="tabular-nums">{amount}</span>
              </li>
            ))}
          </ul>
          <i className="absolute bottom-0 left-0 h-[18cqw] w-1/2 rounded-tr-full bg-[#ff3d14]" />
          <i className="absolute right-0 bottom-0 h-[18cqw] w-1/2 rounded-tl-full bg-[#ffc4dc]" />
        </Page>
      </Drift>
    </>
  );
}

const BARS: [height: number, color: string, share: number][] = [
  [26, white, 1],
  [38, ink, 1],
  [33, white, 1],
  [58, ink, 1],
  [82, white, 2],
  [70, red, 1],
  [46, ink, 1],
];

function Charts() {
  return (
    <div className="absolute inset-0 flex items-end">
      {BARS.map(([height, color, share]) => (
        <i
          key={height}
          className="rise rounded-t-full"
          style={{ height: `${height}cqh`, background: color, flex: share }}
        />
      ))}
    </div>
  );
}

function Scripts() {
  return [32, -44, 60].map((x, row) => (
    <Drift
      key={x}
      x={x}
      className={cn(
        "-inset-x-[100cqw] h-[36.5cqh]",
        ["top-[17cqh]", "top-[42cqh]", "top-[67cqh]"][row],
      )}
    >
      <div
        className="size-full bg-[length:auto_100%] bg-center bg-repeat-x"
        style={{ backgroundImage: `url(/home/scripts-${row + 1}.svg)` }}
      />
    </Drift>
  ));
}

const DIM: Colors = [["#0e0e0e", "#1d1d1d"]];
const GLOW: Colors = [
  ["linear-gradient(#2a0a5e, #0b1a6b)", "linear-gradient(100deg, #7df9ff, #5b6bff 50%, #ff4fd8)"],
  ["linear-gradient(#ff3d14, #ff8a00)", "radial-gradient(#fff36b, #ffb800)"],
  [
    "repeating-linear-gradient(45deg, #0e0e0e 0 3%, #ffc4dc 3% 6%)",
    "conic-gradient(#ff3d14, #ffc4dc, #ff3d14)",
  ],
  ["radial-gradient(#ff9db8, #ff3d14)", "repeating-radial-gradient(#0e0e0e 0 4%, #ffffff 4% 8%)"],
  ["linear-gradient(#00d5b0, #006d8f)", "linear-gradient(#ffffff, #8df7e3)"],
  [
    "conic-gradient(#0b1a6b, #ff4fd8, #0b1a6b)",
    "linear-gradient(100deg, #ffffff, #b9b9c9 40%, #4a4a5c 55%, #ffffff)",
  ],
];

function Effects() {
  return [2, 3].map((columns) => (
    <div key={columns} className={columns === 2 ? "sm:hidden" : "max-sm:hidden"}>
      <div className="absolute inset-0">
        <Tiles word="TAKUMI" colors={DIM} columns={columns} />
      </div>
      <div className="lens absolute inset-0">
        <Tiles word="TAKUMI" colors={GLOW} columns={columns} />
      </div>
    </div>
  ));
}

/** Where the next panel lies inside this one: its center from the middle, and its size. */
type Window = { x: string; y: string; phone?: { x: string; y: string }; size: number };

const PANELS: {
  name: string;
  to: string;
  art: ReactNode;
  color: string;
  /** Whether the art moves without the page being scrolled. */
  moves?: boolean;
  next?: Window;
}[] = [
  {
    name: "Share images",
    to: "/docs/templates",
    art: <ShareImages />,
    color: "bg-[#ff3d14] text-[#0e0e0e]",
    next: { x: "33.5cqw", y: "28cqh", phone: { x: "26cqw", y: "30cqh" }, size: 0.3 },
  },
  {
    name: "Animations",
    to: "/docs/animation",
    art: <Animations />,
    moves: true,
    color: "bg-white text-[#0e0e0e]",
    next: { x: "0cqw", y: "28cqh", size: 0.19 },
  },
  {
    name: "PDFs",
    to: "/docs/pdf",
    art: <Pdfs />,
    color: "bg-[#0e0e0e] text-white",
    next: { x: "49cqh", y: "32cqh", phone: { x: "9cqw", y: "30cqh" }, size: 0.25 },
  },
  {
    name: "Charts",
    to: "/docs/charts",
    art: <Charts />,
    color: "bg-[#ffc4dc] text-[#0e0e0e]",
    next: { x: "12.5cqw", y: "20cqh", size: 0.18 },
  },
  {
    name: "Any script",
    to: "/docs/fonts",
    art: <Scripts />,
    color: "bg-white text-[#0e0e0e]",
    next: { x: "0cqw", y: "10cqh", size: 0.26 },
  },
  { name: "Effects", to: "/docs/effects", art: <Effects />, color: "bg-[#0e0e0e] text-white" },
];

/** How far the page scrolls, in screens, for a panel to come up and for it to rest. */
const ZOOM = 0.8;
const REST = 0.4;
const LENGTH = (PANELS.length - 1) * (ZOOM + REST) + REST;

/** Growing to 1 / size at an even pace to the eye, slow at both ends. */
function easing(size: number) {
  const steps = Array.from({ length: 25 }, (_, step) => {
    const time = step / 24;
    const pace = time * time * (3 - 2 * time);

    return ((1 / size) ** pace - 1) / (1 / size - 1);
  });

  return `linear(${steps.map((step) => step.toFixed(4)).join(", ")})`;
}

/** The part of the scroll in which the panel at `index` makes way for the next. */
function range(index: number) {
  const start = REST + index * (ZOOM + REST);
  const percent = (screens: number) => `contain ${((screens / LENGTH) * 100).toFixed(2)}%`;

  return `${percent(start)} ${percent(start + ZOOM)}`;
}

/** A panel, and the ones after it in its window. */
function Panel({ index }: { index: number }) {
  const { name, to, art, color, moves, next } = PANELS[index];
  const style: Vars = {
    "--in": index === 0 ? "entry 0% entry 100%" : range(index - 1),
    "--out": range(index),
    ...(next && {
      "--wide-x": next.x,
      "--wide-y": next.y,
      "--phone-x": next.phone?.x ?? next.x,
      "--phone-y": next.phone?.y ?? next.y,
      "--size": next.size,
      "--pace": easing(next.size),
    }),
  };

  return (
    <div className={cn("world", next && "zoom")} style={style}>
      <section className={cn("panel", color)} data-panel={index}>
        <div aria-hidden>{art}</div>
        <h2 className="absolute top-5 left-5 text-[clamp(3rem,9cqw,8.5rem)] leading-[0.9] font-semibold tracking-[-0.055em] sm:top-8 sm:left-8">
          <Link
            to={to}
            className="outline-none after:absolute after:-inset-8 after:h-[100svh] after:w-[100vw] focus-visible:underline"
          >
            {name}
          </Link>
        </h2>
        {moves && <PauseButton className="absolute top-5 right-3 sm:top-8 sm:right-6" />}
      </section>
      {next && (
        <div className="window">
          <Panel index={index + 1} />
        </div>
      )}
    </div>
  );
}

/** What Takumi makes, one screen each. Every panel lies inside the one before it. */
export function Panels() {
  const style: Vars = { "--length": LENGTH };

  return (
    <Dive className="dive" style={style} zoom={ZOOM + REST}>
      <div className="stage">
        <Panel index={0} />
      </div>
    </Dive>
  );
}
