import { Mark } from "../../../docs/app/components/mark";

export const name = "readme-banner";

export const width = 960;
export const height = 240;

export const fonts = ["geist/Geist[wght].woff2"];

const HOLD = 3000;
const MOVE = 1100;

export const animation = { durationMs: 2 * (HOLD + MOVE), fps: 30, dpr: 2, lossless: true };

/** The word holds in one row, wraps into two, and goes back. */
export function timeline(fps: number) {
  const frames = Math.round((MOVE * fps) / 1000);

  return [0, HOLD + MOVE].flatMap((start) => [
    { ms: start, durationMs: HOLD },
    ...Array.from({ length: frames }, (_, index) => ({
      ms: start + HOLD + (MOVE * (index + 1)) / (frames + 1),
      durationMs: Math.round(((index + 1) * MOVE) / frames) - Math.round((index * MOVE) / frames),
    })),
  ]);
}

const ease = (t: number) => (t < 0.5 ? 4 * t ** 3 : 1 - (2 - 2 * t) ** 3 / 2);

export function frame(ms: number) {
  const moved = ease(Math.max(0, (ms % (HOLD + MOVE)) - HOLD) / MOVE);

  return <ReadmeBanner columns={6 / 2 ** (ms < HOLD + MOVE ? moved : 1 - moved)} />;
}

export default function ReadmeBanner({ columns = 6 }: { columns?: number }) {
  return (
    <div
      style={{
        display: "flex",
        alignItems: "center",
        width: "100%",
        height: "100%",
        overflow: "hidden",
        borderRadius: 48,
        backgroundColor: "#ffc2a6",
        color: "#121212",
        fontFamily: "Geist",
      }}
    >
      <div style={{ width: 540, height: 240, flexShrink: 0 }}>
        <Mark columns={columns} />
      </div>
      <div
        style={{
          marginLeft: 36,
          fontSize: 45,
          fontWeight: 600,
          lineHeight: 1,
          letterSpacing: "-0.045em",
        }}
      >
        JSX and CSS to
        <br />
        images and PDFs.
        <br />
        No browser.
      </div>
    </div>
  );
}
