import { resolve } from "node:path";
import { spawn } from "bun";
import { render } from "takumi-js";
import { css, getHighlighterTokens, Scene } from "./Scene";

const fps = 30;
const durationSeconds = 4;
const totalFrames = fps * durationSeconds;
const devicePixelRatio = 1.2;
const width = 1200 * devicePixelRatio;
const height = 630 * devicePixelRatio;
const outputPath = resolve(import.meta.dir, "../output/animation.mp4");
const thumbnailPath = resolve(import.meta.dir, "../output/thumbnail.webp");

const tokens = await getHighlighterTokens();

const images = [
  { src: "logo.svg", path: "takumi.svg" },
  { src: "background.jpg", path: "martin-martz-W0NRebXbsjM-unsplash.jpg" },
].map(({ src, path }) => ({
  src,
  data: () => Bun.file(resolve(import.meta.dir, "../../../assets/images", path)).arrayBuffer(),
}));

const options = { width, height, devicePixelRatio, css, images };

const thumbnail = await render(<Scene tokens={tokens} showPlayButton />, {
  ...options,
  format: "webp",
  timeMs: 2500,
});

await Bun.write(thumbnailPath, thumbnail);
console.log(`Wrote ${thumbnailPath}`);

const ffmpeg = spawn(
  [
    "ffmpeg",
    "-y",
    "-f",
    "rawvideo",
    "-pixel_format",
    "rgba",
    "-video_size",
    `${width}x${height}`,
    "-framerate",
    `${fps}`,
    "-i",
    "pipe:0",
    "-vf",
    "format=yuv420p10le",
    "-c:v",
    "libx265",
    "-crf",
    "16",
    "-preset",
    "medium",
    "-tag:v",
    "hvc1",
    outputPath,
  ],
  { stdin: "pipe", stdout: "ignore", stderr: "ignore" },
);

const scene = <Scene tokens={tokens} />;

console.log(`Rendering ${totalFrames} frames...`);

const frames = Array.from({ length: totalFrames }, (_, i) =>
  render(scene, { ...options, format: "raw", timeMs: Math.round((i / fps) * 1000) }),
);

for (const frame of frames) {
  ffmpeg.stdin.write(await frame);
}

ffmpeg.stdin.end();

const exitCode = await ffmpeg.exited;

if (exitCode !== 0) {
  console.error(`ffmpeg failed with exit code ${exitCode}`);
  process.exit(1);
}

console.log(`Wrote ${outputPath}`);
