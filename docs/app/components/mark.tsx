const red = "#ff3d14";
const ink = "#0e0e0e";
const pink = "#ffc4dc";
const white = "#ffffff";
const arch = "50% 50% 0 0 / 60% 60% 0 0";
const bowl = "0 0 50% 50% / 0 0 60% 60%";

/** The paper and the ink of each letter in turn. */
const colors = [
  [red, ink],
  [white, red],
  [ink, pink],
  [pink, ink],
  [ink, white],
  [white, red],
] as const;

type Box = [x: number, y: number, w: number, h: number, fill: "ink" | "paper", radius?: string];

/** Each letter is boxes: left, top, width, and height in percent, a fill, and a radius. */
const letters: Record<string, Box[]> = {
  A: [
    [0, 0, 100, 100, "ink", arch],
    [34, 34, 32, 20, "paper", "50%"],
    [34, 72, 32, 29, "paper", arch],
  ],
  I: [
    [0, 0, 100, 30, "ink", "50%"],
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
    [0, 0, 100, 100, "ink"],
    [44, 0, 56, 62, "paper", "0 0 0 100%"],
  ],
  M: [
    [0, 0, 50, 100, "ink", arch],
    [50, 0, 50, 100, "ink", arch],
    [19, 46, 12, 54, "paper", arch],
    [69, 46, 12, 54, "paper", arch],
  ],
  O: [
    [0, 0, 100, 100, "ink", "50%"],
    [33, 33, 34, 34, "paper", "50%"],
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

/**
 * A word in the letters of the logo mark, one tile each.
 * Without `columns`, a style sheet sets them on `.mark`.
 */
export function Mark({ word, columns }: { word: string; columns?: number }) {
  return (
    <div
      className="mark"
      style={{
        display: "grid",
        width: "100%",
        height: "100%",
        gridAutoRows: "1fr",
        gridTemplateColumns: columns && `repeat(${columns}, 1fr)`,
      }}
    >
      {[...word].map((letter, index) => {
        const [paper, ink] = colors[index % colors.length];

        return (
          <div
            key={index}
            style={{ position: "relative", overflow: "hidden", backgroundColor: paper }}
          >
            {letters[letter]?.map(([x, y, w, h, fill, borderRadius], box) => (
              <i
                key={box}
                style={{
                  position: "absolute",
                  left: `${x}%`,
                  top: `${y}%`,
                  width: `${w}%`,
                  height: `${h}%`,
                  backgroundColor: fill === "ink" ? ink : paper,
                  borderRadius,
                }}
              />
            ))}
          </div>
        );
      })}
    </div>
  );
}
