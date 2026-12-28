const orange = "#ff6038";
const ink = "#121212";
const pink = "#ffb0d3";
const white = "#ffffff";
const oval = "50%";
const arch = "50% 50% 0 0 / 60% 60% 0 0";
const bowl = "0 0 50% 50% / 0 0 60% 60%";

type Box = [x: number, y: number, w: number, h: number, fill: "ink" | "paper", radius?: string];
export type Colors = readonly (readonly [paper: string, ink: string])[];

/** Each letter is boxes: left, top, width, and height in percent, a fill, and a radius. */
const letters: Record<string, Box[]> = {
  A: [
    [0, 0, 100, 100, "ink", arch],
    [34, 34, 32, 20, "paper", oval],
    [34, 72, 32, 29, "paper", arch],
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
  M: [
    [0, 0, 50, 100, "ink", arch],
    [50, 0, 50, 100, "ink", arch],
    [19, 46, 12, 54, "paper", arch],
    [69, 46, 12, 54, "paper", arch],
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
