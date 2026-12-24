import { render, type RenderOptions } from "takumi-js";

export const css = `
  .mark { display: grid; width: 100%; height: 100%; grid: auto-flow 1fr / 1fr 1fr; }
  @media (min-aspect-ratio: 1/1) { .mark { grid-template-columns: repeat(3, 1fr) } }
  @media (min-aspect-ratio: 5/2) { .mark { grid-template-columns: repeat(6, 1fr) } }
  @media (max-aspect-ratio: 2/5) { .mark { grid-template-columns: 1fr } }
  .mark > div { position: relative; overflow: hidden }
  .mark i { position: absolute }
`;

const red = "#ff3d14";
const ink = "#0e0e0e";
const pink = "#ffc4dc";
const white = "#ffffff";
const arch = "50% 50% 0 0 / 60% 60% 0 0";
const bowl = "0 0 50% 50% / 0 0 60% 60%";

/** Each letter is boxes: left, top, width, and height in percent, a color, and a radius. */
const letters: [paper: string, boxes: [number, number, number, number, string, string?][]][] = [
  [
    red,
    [
      [0, 0, 100, 36, ink],
      [31, 0, 38, 100, ink],
    ],
  ],
  [
    white,
    [
      [0, 0, 100, 100, red, arch],
      [34, 34, 32, 20, white, "50%"],
      [34, 72, 32, 29, white, arch],
    ],
  ],
  [
    ink,
    [
      [0, 0, 36, 100, pink],
      [36, 0, 64, 50, pink, "0 0 100% 0"],
      [36, 50, 64, 50, pink, "0 100% 0 0"],
      [36, 0, 36, 30, ink, "0 0 100% 0"],
      [36, 70, 36, 31, ink, "0 100% 0 0"],
    ],
  ],
  [
    pink,
    [
      [0, 0, 100, 100, ink, bowl],
      [36, 0, 28, 58, pink, bowl],
    ],
  ],
  [
    ink,
    [
      [0, 0, 50, 100, white, arch],
      [50, 0, 50, 100, white, arch],
      [19, 46, 12, 54, ink, arch],
      [69, 46, 12, 54, ink, arch],
    ],
  ],
  [
    white,
    [
      [0, 0, 100, 30, red, "50%"],
      [0, 36, 100, 64, red],
    ],
  ],
];

export function Mark() {
  return (
    <div className="mark">
      {letters.map(([paper, boxes], letter) => (
        <div key={letter} style={{ background: paper }}>
          {boxes.map(([x, y, w, h, background, borderRadius], box) => (
            <i
              key={box}
              style={{
                left: `${x}%`,
                top: `${y}%`,
                width: `${w}%`,
                height: `${h}%`,
                background,
                borderRadius,
              }}
            />
          ))}
        </div>
      ))}
    </div>
  );
}

export const draw = (options: RenderOptions) => render(<Mark />, { ...options, css });
