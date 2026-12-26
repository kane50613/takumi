const orange = "#ff6038";
const ink = "#121212";
const pink = "#ffb0d3";
const white = "#ffffff";
const oval = "50%";
const arch = "50% 50% 0 0 / 60% 60% 0 0";
const bowl = "0 0 50% 50% / 0 0 60% 60%";
const side = "0 60% 60% 0 / 0 50% 50% 0";

type Box = [x: number, y: number, w: number, h: number, fill: "ink" | "paper", radius?: string];
export type Colors = readonly (readonly [paper: string, ink: string])[];

/** Each letter is boxes: left, top, width, and height in percent, a fill, and a radius. */
const letters: Record<string, Box[]> = {
  A: [
    [0, 0, 100, 100, "ink", arch],
    [34, 34, 32, 20, "paper", oval],
    [34, 72, 32, 29, "paper", arch],
  ],
  B: [
    [0, 0, 40, 100, "ink"],
    [0, 0, 100, 51, "ink", side],
    [0, 49, 100, 51, "ink", side],
    [34, 17, 34, 17, "paper", side],
    [34, 66, 34, 17, "paper", side],
  ],
  C: [
    [0, 0, 100, 100, "ink", oval],
    [33, 33, 34, 34, "paper", oval],
    [50, 33, 50, 34, "paper"],
  ],
  D: [
    [0, 0, 100, 100, "ink", side],
    [34, 30, 34, 40, "paper", side],
  ],
  E: [
    [0, 0, 100, 100, "ink"],
    [38, 26, 62, 15, "paper"],
    [38, 59, 62, 15, "paper"],
  ],
  G: [
    [0, 0, 100, 100, "ink", oval],
    [33, 33, 34, 34, "paper", oval],
    [50, 33, 50, 16, "paper"],
    [56, 49, 44, 51, "ink"],
    [50, 84, 50, 16, "ink"],
  ],
  H: [
    [0, 0, 100, 100, "ink"],
    [34, 0, 32, 34, "paper", bowl],
    [34, 66, 32, 34, "paper", arch],
  ],
  I: [
    [0, 0, 100, 30, "ink", oval],
    [0, 36, 100, 64, "ink"],
  ],
  K: [
    [0, 0, 36, 100, "ink"],
    [36, 0, 64, 50, "ink", "0 0 100% 0"],
    [36, 50, 64, 50, "ink", "0 100% 0 0"],
    [36, 0, 36, 30, "paper", "0 0 100% 0"],
    [36, 70, 36, 31, "paper", "0 100% 0 0"],
  ],
  L: [
    [0, 0, 40, 100, "ink"],
    [0, 64, 100, 36, "ink"],
  ],
  M: [
    [0, 0, 50, 100, "ink", arch],
    [50, 0, 50, 100, "ink", arch],
    [19, 46, 12, 54, "paper", arch],
    [69, 46, 12, 54, "paper", arch],
  ],
  O: [
    [0, 0, 100, 100, "ink", oval],
    [33, 33, 34, 34, "paper", oval],
  ],
  P: [
    [0, 0, 36, 100, "ink"],
    [0, 0, 100, 64, "ink", side],
    [34, 22, 34, 20, "paper", side],
  ],
  R: [
    [0, 0, 36, 100, "ink"],
    [0, 0, 100, 58, "ink", side],
    [34, 20, 34, 18, "paper", side],
    [36, 54, 64, 46, "ink", "0 100% 0 0"],
    [36, 74, 30, 27, "paper", "0 100% 0 0"],
  ],
  T: [
    [0, 0, 100, 36, "ink"],
    [31, 0, 38, 100, "ink"],
  ],
  U: [
    [0, 0, 100, 100, "ink", bowl],
    [36, 0, 28, 58, "paper", bowl],
  ],
};

const LOGO: Colors = [
  [orange, ink],
  [white, orange],
  [ink, pink],
  [pink, ink],
  [ink, white],
  [white, ink],
];

/** The letters of the blog lie on the page itself, in either theme. */
const LIT: Record<string, Colors> = {
  Blog: [["var(--background)", "linear-gradient(100deg, #ffb0d3, #ff6038)"]],
  Product: [["var(--background)", "linear-gradient(100deg, #ff6038, #d6337c)"]],
  Tech: [["var(--background)", "linear-gradient(100deg, #ff6038, #ff8fc0)"]],
};

/** Where a box sits in its tile, so that boxes of one letter share one gradient. */
const offset = (start: number, size: number) => (size < 100 ? (start / (100 - size)) * 100 : 0);

/** One letter, over the whole of the positioned box around it. */
export function Letter({ children, paper, ink }: { children: string; paper: string; ink: string }) {
  return letters[children].map(([x, y, w, h, fill, borderRadius], box) => (
    <i
      key={box}
      style={{
        position: "absolute",
        left: `${x}%`,
        top: `${y}%`,
        width: `${w}%`,
        height: `${h}%`,
        background: fill === "ink" ? ink : paper,
        backgroundSize: `${1e4 / w}% ${1e4 / h}%`,
        backgroundPosition: `${offset(x, w)}% ${offset(y, h)}%`,
        borderRadius,
      }}
    />
  ));
}

/**
 * The letters in rows of `columns`. Between two whole counts the word wraps like a ribbon: a letter
 * cut off at the end of a row goes on at the start of the next.
 */
export function Tiles({
  word,
  colors,
  columns,
}: {
  word: string;
  colors: Colors;
  columns: number;
}) {
  const width = 100 / columns;
  const height = (100 * columns) / word.length;
  const tiles = [];

  for (let row = 0; row * columns < word.length; row++) {
    for (let index = Math.floor(row * columns); index < (row + 1) * columns; index++) {
      const letter = index % word.length;
      const [paper, ink] = colors[letter % colors.length];

      tiles.push(
        <div
          key={`${row} ${index}`}
          style={{
            position: "absolute",
            left: `${(index - row * columns) * width}%`,
            top: `${row * height}%`,
            // The next letter covers the extra, which closes the gap that rounding can leave.
            width: `calc(${width}% + 0.05px)`,
            height: `calc(${height}% + 0.05px)`,
            overflow: "hidden",
            background: paper,
          }}
        >
          <Letter paper={paper} ink={ink}>
            {word[letter]}
          </Letter>
        </div>,
      );
    }
  }

  return (
    <div style={{ position: "relative", width: "100%", height: "100%", overflow: "hidden" }}>
      {tiles}
    </div>
  );
}

/** How many letters stand side by side in a frame of this shape. */
export function columnsFor({ width, height }: { width: number; height: number }): number {
  const aspect = width / height;

  if (aspect >= 2.5) {
    return 6;
  }
  if (aspect >= 1) {
    return 3;
  }

  return aspect > 0.4 ? 2 : 1;
}

/** The logo mark. */
export function Mark({ columns }: { columns: number }) {
  return <Tiles word="TAKUMI" colors={LOGO} columns={columns} />;
}

/** The name of the blog or of a tag, in the letters of the logo mark. As wide as its height asks for. */
export function Word({ children }: { children: string }) {
  return (
    <div aria-hidden style={{ height: "100%", aspectRatio: `${children.length} / 1` }}>
      <Tiles word={children.toUpperCase()} colors={LIT[children]} columns={children.length} />
    </div>
  );
}
