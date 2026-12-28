import { join } from "node:path";
import type { CSSProperties, ReactNode } from "react";
import { renderSvg } from "takumi-js";
import { googleFonts } from "takumi-js/helpers";
import { Letter } from "../../docs/app/components/mark";

const TILE = { width: 160, height: 240 };
const LOOP = 13;

const night = "#121212";
const orange = "#ff6038";
const peach = "#ffc2a6";
const pink = "#ffb0d3";
const white = "#ffffff";

/** When the first and the second scene stand still, in percent of the loop. */
const HOLDS = [
  [10, 44],
  [50, 82],
] as const;
/** How long a slide takes, in percent of the loop. */
const SLIDE = 6;
/** Seconds between two letters. The motion starts with one of them and passes through the word. */
const STAGGER = 0.2;

/** A drawing that Takumi turns into SVG. It rises into its scene as number `rise`, or moves as the CSS `animation` says. */
type Layer = { node: ReactNode; rise?: number; animation?: string };
type Scene = { ground: string; layers: Layer[] };
/** A letter, and what stands behind it. */
type Tile = { letter: string; paper: string; ink: string; scenes: [Scene, Scene] };

function Box({ x, y, width, height, ...style }: CSSProperties & Record<"x" | "y", number>) {
  return <div style={{ position: "absolute", left: x, top: y, width, height, ...style }} />;
}

/** `items` one after another, each for the same part of a scene. */
const turns = (scene: number, items: string[], color: string, fontSize: number): Layer[] =>
  items.map((item, index) => ({
    node: (
      <div
        style={{
          display: "flex",
          width: "100%",
          height: "100%",
          alignItems: "center",
          justifyContent: "center",
          color,
          fontSize,
          fontWeight: 900,
          lineHeight: 1,
        }}
      >
        {item}
      </div>
    ),
    animation: `turn-${scene}-${index} ${LOOP}s var(--delay) step-end both infinite`,
  }));

const invoice = (
  <div
    style={{
      position: "absolute",
      left: 20,
      top: 34,
      width: 120,
      height: 206,
      padding: "14px 12px",
      display: "flex",
      flexDirection: "column",
      gap: 9,
      borderRadius: "8px 8px 0 0",
      background: white,
      color: night,
      fontSize: 10,
      lineHeight: 1,
    }}
  >
    <div style={{ width: 20, height: 20, borderRadius: "10px 10px 0 0", background: orange }} />
    <div style={{ margin: "4px 0 6px", fontSize: 25, fontWeight: 600, letterSpacing: "-0.05em" }}>
      €10,140
    </div>
    {[
      ["Signage", "2,160"],
      ["Pictograms", "2,880"],
      ["Maps", "3,400"],
      ["Style guide", "1,700"],
    ].map(([item, price]) => (
      <div key={item} style={{ display: "flex", justifyContent: "space-between" }}>
        <span>{item}</span>
        <span>{price}</span>
      </div>
    ))}
    <div style={{ display: "flex", marginTop: 8, height: 60, gap: 4 }}>
      <div style={{ flex: 1, borderRadius: "0 40px 0 0", background: night }} />
      <div style={{ flex: 1, borderRadius: "40px 0 0", background: pink }} />
    </div>
  </div>
);

const headline: CSSProperties = {
  position: "absolute",
  left: 16,
  top: 16,
  fontSize: 28,
  fontWeight: 600,
  lineHeight: 1,
  letterSpacing: "-0.04em",
};

const ticket = (
  <div
    style={{
      position: "absolute",
      left: 22,
      top: 30,
      width: 116,
      height: 180,
      padding: 14,
      borderRadius: 16,
      background: night,
      color: white,
      fontSize: 11,
      lineHeight: 1.3,
    }}
  >
    <div style={{ fontSize: 27, fontWeight: 600, lineHeight: 1, letterSpacing: "-0.04em" }}>
      Row 12
      <br />
      Seat 7
    </div>
    <div style={{ marginTop: 10 }}>Fri 14 May, 19:30</div>
    <Box x={-10} y={104} width={20} height={20} borderRadius="50%" background={pink} />
    <Box x={106} y={104} width={20} height={20} borderRadius="50%" background={pink} />
    {[4, 2, 6, 2, 3, 7, 2, 4, 2, 5, 3].map((width, bar) => (
      <Box key={bar} x={15 + bar * 8} y={132} width={width} height={34} background={white} />
    ))}
  </div>
);

const bars = [
  [92, night],
  [150, white],
  [196, orange],
  [124, night],
] as const;

const words = ["匠", "た", "ต", "타"];

const tiles: Tile[] = [
  {
    letter: "T",
    paper: orange,
    ink: night,
    scenes: [
      {
        ground: night,
        layers: [{ node: invoice, rise: 0 }],
      },
      { ground: pink, layers: [{ node: ticket, rise: 0 }] },
    ],
  },
  {
    letter: "A",
    paper: white,
    ink: orange,
    scenes: [
      {
        ground: pink,
        layers: bars.map(([height, background], index) => ({
          node: (
            <Box
              x={index * 40}
              y={240 - height}
              width={40}
              height={height}
              borderRadius="20px 20px 0 0"
              background={background}
            />
          ),
          rise: index,
        })),
      },
      {
        ground: night,
        layers: [
          {
            node: (
              <>
                <Box x={24} y={40} width={112} height={112} borderRadius={20} background={pink} />
                <Box
                  x={24}
                  y={96}
                  width={56}
                  height={56}
                  borderRadius="0 56px 0 20px"
                  background={orange}
                />
                <Box
                  x={80}
                  y={40}
                  width={56}
                  height={56}
                  borderRadius="0 20px 0 56px"
                  background={white}
                />
              </>
            ),
            rise: 0,
          },
          ...[0, 1, 2, 3, 4, 5].map((bar) => ({
            node: (
              <Box
                x={24 + bar * 20}
                y={172}
                width={12}
                height={90}
                borderRadius={6}
                background={white}
              />
            ),
            animation: `beat ${0.5 + ((bar * 5) % 6) * 0.08}s ease-in-out infinite alternate`,
          })),
        ],
      },
    ],
  },
  {
    letter: "K",
    paper: night,
    ink: pink,
    scenes: [
      {
        ground: peach,
        layers: [
          {
            node: (
              <Box x={36} y={84} width={88} height={88} borderRadius="50%" background={orange} />
            ),
            rise: 1,
          },
          {
            node: (
              <>
                <Box
                  x={0}
                  y={156}
                  width={160}
                  height={160}
                  borderRadius="80px 80px 0 0"
                  background={night}
                />
                <Box
                  x={52}
                  y={196}
                  width={108}
                  height={108}
                  borderRadius="54px 54px 0 0"
                  background={pink}
                />
                <div style={{ ...headline, color: night }}>
                  Kyoto
                  <br />
                  in May
                </div>
              </>
            ),
          },
        ],
      },
      {
        ground: white,
        layers: [
          {
            node: (
              <>
                <Box
                  x={0}
                  y={80}
                  width={80}
                  height={80}
                  borderRadius="0 80px 0 0"
                  background={orange}
                />
                <Box
                  x={80}
                  y={160}
                  width={80}
                  height={80}
                  borderRadius="80px 0 0"
                  background={night}
                />
              </>
            ),
            rise: 1,
          },
          {
            node: (
              <>
                <Box
                  x={80}
                  y={80}
                  width={80}
                  height={80}
                  borderRadius="0 0 0 80px"
                  background={pink}
                />
                <Box x={0} y={160} width={80} height={80} borderRadius="50%" background={peach} />
              </>
            ),
            rise: 2,
          },
          {
            node: (
              <div style={{ ...headline, color: night }}>
                Release
                <br />
                2.0
              </div>
            ),
          },
        ],
      },
    ],
  },
  {
    letter: "U",
    paper: pink,
    ink: night,
    scenes: [
      {
        ground: orange,
        layers: turns(0, words, white, 136),
      },
      { ground: peach, layers: turns(1, ["5", "4", "3", "2", "1"], night, 190) },
    ],
  },
  {
    letter: "M",
    paper: night,
    ink: white,
    scenes: [
      {
        ground: white,
        layers: [
          {
            node: (
              <Box x={52} y={96} width={56} height={56} borderRadius="50%" background={orange} />
            ),
            animation: "bounce 0.7s cubic-bezier(0.3, 0, 0.7, 1) infinite alternate",
          },
          {
            node: (
              <>
                <Box
                  x={0}
                  y={152}
                  width={160}
                  height={88}
                  borderRadius="80px 80px 0 0"
                  background={night}
                />
                <Box
                  x={52}
                  y={200}
                  width={56}
                  height={40}
                  borderRadius="28px 28px 0 0"
                  background={white}
                />
              </>
            ),
          },
        ],
      },
      {
        ground: orange,
        layers: [0, 1, 2, 3, 4, 5].map((row) => ({
          node: [0, 1, 2, 3].map((column) => (
            <Box
              key={column}
              x={column * 40 + 4}
              y={row * 40 + 4}
              width={32}
              height={32}
              borderRadius="50%"
              background={(row + column) % 3 ? white : night}
            />
          )),
          animation: `sway 1.6s ${row * -0.27}s ease-in-out infinite alternate`,
        })),
      },
    ],
  },
  {
    letter: "I",
    paper: white,
    ink: night,
    scenes: [
      {
        ground: "#2b1a6b",
        layers: [
          {
            node: [210, 160, 110, 60].map((size, index) => (
              <Box
                key={size}
                x={(160 - size) / 2}
                y={(240 - size) / 2}
                width={size}
                height={size}
                borderRadius="50%"
                backgroundImage={
                  index % 2
                    ? "linear-gradient(90deg, #ffb0d3, #ff6038)"
                    : "linear-gradient(90deg, #2d5bff, #ff4fa3)"
                }
              />
            )),
            animation: "spin 6s linear infinite",
          },
        ],
      },
      { ground: pink, layers: turns(1, ["🍣", "🎨", "🚀", "🍜", "🎏"], night, 104) },
    ],
  },
];

const fonts = [
  { name: "Geist", data: await Bun.file("../../assets/fonts/geist/Geist[wght].woff2").bytes() },
  ...(await googleFonts([
    { name: "Noto Sans JP", weight: 900 },
    { name: "Noto Sans KR", weight: 900 },
    { name: "Kanit", weight: 900 },
  ])),
];

let drawings = 0;

/** The SVG of a tile, under ids that no other drawing in the file has. */
async function draw(node: ReactNode): Promise<string> {
  const id = `d${drawings++}`;
  const svg = await renderSvg(
    <div style={{ position: "relative", width: "100%", height: "100%", fontFamily: "Geist" }}>
      {node}
    </div>,
    { ...TILE, fonts },
  );

  return svg
    .replace(/^<svg[^>]*>|<\/svg>$/g, "")
    .replace(/(id="|href="#|url\(#)/g, `$1${id}`)
    .replace(/\n\s*/g, "");
}

const ground = (fill: string) => `<rect width="161" height="240" fill="${fill}"/>`;

const drawScene = async ({ ground: fill, layers }: Scene, scene: number, delay: number) => {
  const drawn = await Promise.all(
    layers.map(async ({ node, rise, animation }) => {
      const layer = await draw(node);
      const move =
        rise === undefined
          ? animation
          : `rise-${scene} ${LOOP}s ${(delay + rise * 0.12).toFixed(2)}s both infinite`;

      return move ? `<g style="animation:${move}">${layer}</g>` : layer;
    }),
  );

  return ground(fill) + drawn.join("");
};

const columns = await Promise.all(
  tiles.map(async ({ letter, paper, ink, scenes }, index) => {
    const front = await draw(
      <Letter paper={paper} ink={ink}>
        {letter}
      </Letter>,
    );
    const drawn = await Promise.all(
      scenes.map((scene, at) => drawScene(scene, at, index * STAGGER)),
    );
    // Neighbours pass each other: one column goes up, the next one down.
    const [move, step] = index % 2 ? ["down", -TILE.height] : ["up", TILE.height];
    const frames = [`${ground(paper)}${front}`, ...drawn].map(
      (frame, at) =>
        `<svg${at ? "" : ` id="${letter}"`} y="${at * step}" width="161" height="240">${frame}</svg>`,
    );

    return `<g transform="translate(${index * TILE.width})"><g class="${move}" style="--delay:${(index * STAGGER).toFixed(2)}s">${frames.join("")}<use href="#${letter}" y="${frames.length * step}"/></g></g>`;
  }),
);

/** Word, first scene, second scene, word. */
const slide = (name: string, step: number) => {
  const [[from, to], [next, end]] = HOLDS;

  return `@keyframes ${name}{0%,${from - SLIDE}%{transform:none}${from}%,${to}%{transform:translateY(${step}px)}${next}%,${end}%{transform:translateY(${2 * step}px)}${end + SLIDE}%,to{transform:translateY(${3 * step}px)}}.${name}{animation:${name} ${LOOP}s cubic-bezier(.6,0,.3,1) var(--delay) infinite}`;
};

const rises = HOLDS.map(
  ([from], scene) =>
    `@keyframes rise-${scene}{0%,${from - SLIDE / 2}%{transform:translateY(240px);animation-timing-function:cubic-bezier(.2,.8,.2,1)}${from + 5}%,to{transform:none}}`,
);

/** The first item is there when its scene slides in, and the last until it has left. */
const turning = [words.length, 5].flatMap((count, scene) => {
  const [from, to] = HOLDS[scene];

  return Array.from({ length: count }, (_, index) => {
    const start = index ? from + ((to - from) * index) / count : 0;
    const end = index < count - 1 ? from + ((to - from) * (index + 1)) / count : 100;

    return `@keyframes turn-${scene}-${index}{0%{opacity:${index ? 0 : 1}}${start}%{opacity:1}${end}%{opacity:${end < 100 ? 0 : 1}}}`;
  });
});

const css = [
  slide("up", -TILE.height),
  slide("down", TILE.height),
  ...rises,
  ...turning,
  "@keyframes bounce{to{transform:translateY(-84px)}}",
  "@keyframes beat{to{transform:translateY(44px)}}",
  "@keyframes sway{0%{transform:translateX(-10px)}to{transform:translateX(10px)}}",
  "@keyframes spin{to{transform:rotate(1turn)}}[style*=spin]{transform-origin:80px 120px}",
  "@media(prefers-reduced-motion:reduce){*{animation:none!important}}",
].join("");

const [width, height] = [TILE.width * tiles.length, TILE.height];
const svg = `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 ${width} ${height}" width="${width}" height="${height}"><style>${css}</style><clipPath id="frame"><rect width="${width}" height="${height}" rx="48"/></clipPath><g clip-path="url(#frame)">${columns.join("")}</g></svg>`;
const output = join("output", "readme-banner.svg");

await Bun.write(output, svg);
console.log(
  `${output}, ${(svg.length / 1024).toFixed(1)} KB, ${Bun.gzipSync(svg).length} bytes with gzip`,
);
