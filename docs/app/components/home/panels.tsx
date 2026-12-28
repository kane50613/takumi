import type { CSSProperties, ReactNode } from "react";
import { Link } from "waku";
import { cn } from "~/lib/utils";
import { type Colors, Letter, Tiles } from "../mark";
import { PauseButton } from "./pause";
import "./panels.css";

const paper = "var(--paper)";
const ink = "var(--ink)";
const pink = "var(--pink)";

type Vars = CSSProperties & Record<`--${string}`, string | number>;

/** Where something slides in from as its panel scrolls into view. */
const from = (x: string | number, y: string | number): Vars => ({ "--x": x, "--y": y });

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
    <div
      className={cn(
        "@container relative aspect-[1200/630] overflow-hidden rounded-[4cqw]",
        className,
      )}
    >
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
      <div
        className="slide absolute top-[15cqh] -right-[24cqw] sm:-right-[12cqw]"
        style={from("45cqw", 0)}
      >
        <Card title="Release 2.0" className={cn(CARD, "bg-(--night) text-(--day)")}>
          <div className="absolute inset-y-0 right-0 grid aspect-square grid-cols-2">
            <i className="rounded-tl-full bg-(--day)" />
            <i className="rounded-br-full bg-(--petal)" />
            <i className="rounded-tr-full bg-(--petal)" />
            <i className="rounded-bl-full bg-(--day)" />
          </div>
        </Card>
      </div>
      <div className="slide absolute top-[68cqh] left-0 sm:top-[60cqh]" style={from("-45cqw", 0)}>
        <Card title="Kyoto in May" className={cn(CARD, "bg-(--day) text-(--night)")}>
          <i className="absolute top-[11cqw] right-[7cqw] size-[34cqw] rounded-full bg-(--sun)" />
          <i className="absolute right-0 bottom-0 h-[14cqw] w-[52cqw] rounded-tl-full bg-(--night)" />
          <i className="absolute right-0 bottom-0 h-[7cqw] w-[36cqw] rounded-tl-full bg-(--petal)" />
        </Card>
      </div>
      <div
        className="slide absolute top-[41cqh] left-[6cqw] sm:top-[36cqh] sm:left-[18cqw]"
        style={from("-20cqw", 0)}
      >
        <Card title="The slow web, quickly" className={cn(CARD, "bg-(--petal) text-(--night)")}>
          <i className="absolute right-0 bottom-0 h-[50cqw] w-[46cqw] rounded-t-full bg-(--night)" />
          <i className="absolute right-[7cqw] bottom-0 h-[36cqw] w-[32cqw] rounded-t-full bg-(--day)" />
          <i className="absolute right-[14cqw] bottom-0 h-[22cqw] w-[18cqw] rounded-t-full bg-(--petal)" />
        </Card>
      </div>
    </>
  );
}

const HOPPING = [
  { letter: "I", ink: pink, className: "right-[calc(50cqw+var(--width)/2)]", at: 0 },
  { letter: "A", ink: pink, className: "left-[calc(50cqw+var(--width)/2)]", at: 1 },
  { letter: "U", ink, className: "left-[calc(50cqw+var(--width)*1.5)]", at: 0 },
  { letter: "K", ink, className: "right-[calc(50cqw+var(--width)*1.5)]", at: 1 },
];

/** The ball lands on the T at every beat and the T gives way, while the letters beside it hop in turn. */
function Animations() {
  const size: Vars = {
    "--width": "min(88cqw, 80cqh)",
    "--height": "62cqh",
    "--ball": "min(20cqw, 13cqh)",
    "--beat": "0.95s",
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
            <Letter paper={paper} ink={fill}>
              {letter}
            </Letter>
          </div>
        );
      })}
      <div className="struck absolute bottom-0 left-[calc(50cqw-var(--width)/2)] h-(--height) w-(--width)">
        <Letter paper={paper} ink={ink}>
          T
        </Letter>
      </div>
      <i className="ball absolute bottom-(--height) left-[calc(50cqw-var(--ball)/2)] size-(--ball) rounded-full bg-(--sun)" />
    </div>
  );
}

/** An A4 page. */
function Page({ className, children }: { className?: string; children: ReactNode }) {
  return (
    <div
      className={cn(
        "@container relative aspect-[210/297] w-[min(78cqw,50cqh)] overflow-hidden rounded-[2.5cqh]",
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
      <div
        className="slide absolute top-[30cqh] -left-[24cqw] sm:left-[calc(50cqw-74cqh)]"
        style={from(0, "45cqh")}
      >
        <Page className="bg-(--fog) text-(--night)">
          <p className="absolute top-[9cqw] left-[8cqw] text-[17cqw] leading-[0.9] font-semibold tracking-[-0.05em]">
            Annual report
          </p>
          <i className="absolute bottom-0 left-0 h-[64cqw] w-[50cqw] rounded-t-full bg-(--day)" />
          <i className="absolute right-0 bottom-0 h-[86cqw] w-[50cqw] rounded-t-full bg-(--petal)" />
        </Page>
      </div>
      <div
        className="slide absolute top-[64cqh] right-[2cqw] max-sm:z-10 sm:top-[34cqh] sm:right-[calc(50cqw-74cqh)]"
        style={from(0, "70cqh")}
      >
        <Page className="bg-(--petal) text-(--night)">
          <ol className="absolute inset-x-[8cqw] top-[7cqw] text-[11cqw] leading-[1.25] font-semibold tracking-[-0.04em]">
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
      <div
        className="slide absolute top-[13cqh] left-[calc(50cqw-min(39cqw,25cqh))] sm:top-[26cqh]"
        style={from(0, "20cqh")}
      >
        <Page className="bg-(--day) text-(--night)">
          <div className="absolute top-[8cqw] left-[8cqw] size-[17cqw] overflow-hidden rounded-[4cqw] bg-(--night)">
            <Letter paper="var(--night)" ink="var(--petal)">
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
          <i className="absolute bottom-0 left-0 h-[18cqw] w-1/2 rounded-tr-full bg-(--night)" />
          <i className="absolute right-0 bottom-0 h-[18cqw] w-1/2 rounded-tl-full bg-(--petal)" />
        </Page>
      </div>
    </>
  );
}

const BARS: [height: number, color: string, share: number][] = [
  [26, paper, 1],
  [38, ink, 1],
  [33, paper, 1],
  [58, ink, 1],
  [82, paper, 2],
  [70, "var(--rose)", 1],
  [46, ink, 1],
];

function Charts() {
  return (
    <div className="absolute inset-0 flex items-end">
      {BARS.map(([height, color, share]) => (
        <i
          key={height}
          className="bar -mb-[6cqh] rounded-t-full"
          style={{ height: `${height + 6}cqh`, background: color, flex: share }}
        />
      ))}
    </div>
  );
}

function Scripts() {
  return ["top-[17cqh]", "top-[42cqh]", "top-[67cqh]"].map((top, row) => (
    <div
      key={top}
      className={cn(
        "script absolute -inset-x-[100cqw] h-[36.5cqh] mask-center mask-repeat-x mask-size-[auto_100%]",
        row === 1 ? "bg-(--rose)" : "bg-(--ink)",
        top,
      )}
      style={{ maskImage: `url(/home/scripts-${row + 1}.svg)` }}
    />
  ));
}

const DIM: Colors = [["#141414", "#212123"]];
const GLOW: Colors = [
  ["linear-gradient(#2a0a5e, #0b1a6b)", "linear-gradient(100deg, #1f5bff, #5b3bff 50%, #d61fae)"],
  ["linear-gradient(#ff7a1a, #ffa51f)", "radial-gradient(#fff36b, #ffc21a)"],
  [
    "repeating-linear-gradient(45deg, #ff9dc8 0 6%, #ffb0d3 6% 12%)",
    "conic-gradient(#b5179e, #ffc4dc, #b5179e)",
  ],
  ["radial-gradient(#ffb0d3, #ff5fa8)", "repeating-radial-gradient(#121212 0 8%, #33252b 8% 16%)"],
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
      <div className="glow absolute inset-0">
        <Tiles word="TAKUMI" colors={GLOW} columns={columns} />
      </div>
    </div>
  ));
}

/** One thing Takumi makes, a screen high. */
function Panel({
  name,
  to,
  color,
  children,
  moves,
}: {
  name: string;
  to: string;
  color: string;
  children: ReactNode;
  /** Whether the art moves without the page being scrolled. */
  moves?: boolean;
}) {
  return (
    <section className={cn("panel", color)}>
      <div aria-hidden>{children}</div>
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
  );
}

/** What Takumi makes. Each panel moves in its own way. */
export function Panels() {
  return (
    <div className="flex flex-col gap-3 px-3 pt-16 pb-3 sm:pt-24">
      <Panel name="Share images" to="/docs/templates" color="bg-(--mist) text-(--ink)">
        <ShareImages />
      </Panel>
      <div className="grid gap-3 lg:grid-cols-2">
        <Panel name="Animations" to="/docs/animation" color="bg-(--paper) text-(--ink)" moves>
          <Animations />
        </Panel>
        <Panel name="Charts" to="/docs/charts" color="bg-(--pink) text-(--ink)" moves>
          <Charts />
        </Panel>
      </div>
      <Panel name="PDFs" to="/docs/pdf" color="bg-(--night) text-(--day)">
        <Pdfs />
      </Panel>
      <div className="run">
        <Panel name="Any script" to="/docs/fonts" color="bg-(--paper) text-(--ink)">
          <Scripts />
        </Panel>
      </div>
      <Panel name="Effects" to="/docs/effects" color="bg-(--night) text-(--day)">
        <Effects />
      </Panel>
    </div>
  );
}
