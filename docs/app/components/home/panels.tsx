import type { CSSProperties, ReactNode } from "react";
import { Link } from "waku";
import { cn } from "~/lib/utils";
import { type Colors, Letter, Tiles } from "../mark";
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

const CARD = "w-[min(88cqw,96cqh)]";

function ShareImages() {
  return (
    <>
      <Drift x={10} y={62} className="top-[15cqh] -right-[24cqw] sm:-right-[20cqw]">
        <Card title="Release 2.0" className={cn(CARD, "bg-[#0e0e0e] text-white")}>
          <div className="absolute inset-y-0 right-0 grid aspect-square grid-cols-2">
            <i className="rounded-tl-full bg-white" />
            <i className="rounded-br-full bg-[#ffc4dc]" />
            <i className="rounded-tr-full bg-[#ffc4dc]" />
            <i className="rounded-bl-full bg-white" />
          </div>
        </Card>
      </Drift>
      <Drift x={-14} y={84} className="top-[68cqh] left-0 sm:top-[60cqh] sm:left-[3cqw]">
        <Card title="Kyoto in May" className={cn(CARD, "bg-white text-[#0e0e0e]")}>
          <i className="absolute top-[11cqw] right-[7cqw] size-[34cqw] rounded-full bg-[#ff3d14]" />
          <i className="absolute right-0 bottom-0 h-[14cqw] w-[52cqw] rounded-tl-full bg-[#0e0e0e]" />
          <i className="absolute right-0 bottom-0 h-[7cqw] w-[36cqw] rounded-tl-full bg-[#ffc4dc]" />
        </Card>
      </Drift>
      <Drift y={90} className="top-[41cqh] left-[6cqw] sm:top-[36cqh] sm:left-[calc(50cqw-46cqh)]">
        <Card title="The slow web, quickly" className={cn(CARD, "bg-[#ffc4dc] text-[#0e0e0e]")}>
          <i className="absolute right-0 bottom-0 h-[50cqw] w-[46cqw] rounded-t-full bg-[#0e0e0e]" />
          <i className="absolute right-[7cqw] bottom-0 h-[36cqw] w-[32cqw] rounded-t-full bg-white" />
          <i className="absolute right-[14cqw] bottom-0 h-[22cqw] w-[18cqw] rounded-t-full bg-[#ff3d14]" />
        </Card>
      </Drift>
    </>
  );
}

const LETTERS = [..."TAKUMI"];
const INKS = [ink, pink];

/** The ball lands on a letter at every beat, while three rounds of the name pass under it. */
function Animations() {
  const size: Vars = {
    "--size": "min(74cqw, 52cqh)",
    "--beat": "0.62s",
    "--rise": "calc(var(--size) * 0.62)",
  };

  return (
    <Drift y={14} className="inset-0">
      <div style={size}>
        <div className="conveyor absolute bottom-0 left-[calc(50cqw-var(--size)*6.5)] flex">
          {[...LETTERS, ...LETTERS, ...LETTERS].map((letter, index) => {
            const at: Vars = { "--at": (index % 6) - 6 };

            return (
              <div key={index} className="land relative size-(--size)" style={at}>
                <Letter paper={white} ink={INKS[index % 2]}>
                  {letter}
                </Letter>
              </div>
            );
          })}
        </div>
        <i className="ball absolute bottom-[calc(var(--size)*0.84)] left-[calc(50cqw-var(--size)*0.14)] size-[calc(var(--size)*0.28)] rounded-full bg-[#ff3d14]" />
      </div>
    </Drift>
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
      <Drift
        x={30}
        y={52}
        turn={16}
        className="top-[34cqh] -right-[24cqw] sm:right-[calc(50cqw-74cqh)]"
      >
        <Page className="bg-[#ffc4dc] text-[#0e0e0e]">
          <ol className="absolute inset-x-[8cqw] top-[8cqw] text-[13cqw] leading-[1.3] font-semibold tracking-[-0.04em]">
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
          <i className="absolute bottom-0 left-0 h-[50cqw] w-full rounded-t-full bg-[#ff3d14]" />
        </Page>
      </Drift>
      <Drift y={64} className="top-[26cqh] left-[calc(50cqw-min(39cqw,25cqh))]">
        <Page className="bg-white text-[#0e0e0e]">
          <div className="absolute top-[8cqw] left-[8cqw] size-[17cqw] overflow-hidden bg-[#ff3d14]">
            <Letter paper={red} ink={ink}>
              K
            </Letter>
          </div>
          <p className="absolute top-[8cqw] right-[8cqw] text-[6cqw] font-medium">Invoice 031</p>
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

const DAYS: [day: string, height: number, color: string][] = [
  ["Mon", 26, white],
  ["Tue", 38, ink],
  ["Wed", 33, white],
  ["Thu", 52, ink],
  ["Fri", 74, red],
  ["Sat", 46, white],
  ["Sun", 60, ink],
];

function Charts() {
  return (
    <div className="absolute inset-0 flex items-end">
      {DAYS.map(([day, height, color], index) => {
        const bar: Vars = { "--from": `${index * 5}%`, height: `${height}cqh`, background: color };

        return (
          <div
            key={day}
            className="grow flex flex-1 items-end justify-center rounded-t-full pb-[3cqh] text-[min(3.4cqw,1.75rem)] font-medium"
            style={{ ...bar, color: color === ink ? white : ink }}
          >
            {day}
          </div>
        );
      })}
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

const PANELS = [
  {
    name: "Share images",
    to: "/docs/templates",
    art: <ShareImages />,
    color: "bg-[#ff3d14] text-[#0e0e0e]",
  },
  {
    name: "Animations",
    to: "/docs/animation",
    art: <Animations />,
    color: "bg-white text-[#0e0e0e]",
  },
  { name: "PDFs", to: "/docs/pdf", art: <Pdfs />, color: "bg-[#0e0e0e] text-white" },
  { name: "Charts", to: "/docs/charts", art: <Charts />, color: "bg-[#ffc4dc] text-[#0e0e0e]" },
  { name: "Any script", to: "/docs/fonts", art: <Scripts />, color: "bg-white text-[#0e0e0e]" },
  { name: "Effects", to: "/docs/effects", art: <Effects />, color: "bg-[#0e0e0e] text-white" },
];

/** What Takumi makes, one screen each, in the shapes of the mark. */
export function Panels() {
  return (
    <div>
      {PANELS.map(({ name, to, art, color }) => (
        <section key={name} className="panel">
          <div className={color}>
            <div aria-hidden>{art}</div>
            <h2 className="absolute top-5 left-5 text-[clamp(3rem,9cqw,8.5rem)] leading-[0.9] font-semibold tracking-[-0.055em] sm:top-8 sm:left-8">
              <Link
                to={to}
                className="outline-none after:absolute after:-inset-8 after:h-[100svh] after:w-[100vw] focus-visible:underline"
              >
                {name}
              </Link>
            </h2>
          </div>
        </section>
      ))}
    </div>
  );
}
