import { spawn } from "bun";
import { html } from "takumi-js/helpers";
import { Renderer } from "takumi-js/node";

const fps = 60;
const width = 960;
const height = 540;
const speedX = 180;
const speedY = 120;
const clockTw = "text-white text-7xl font-semibold font-mono";

const renderer = new Renderer();
const renderOptions = { width, height, format: "raw" } as const;

const ffplay = spawn(
  [
    "ffplay",
    "-f",
    "rawvideo",
    "-pixel_format",
    "rgba",
    "-video_size",
    `${width}x${height}`,
    "-framerate",
    `${fps}`,
    "-fflags",
    "nobuffer",
    "-flags",
    "low_delay",
    "-framedrop",
    "-sync",
    "video",
    "-vf",
    "setpts=N/FRAME_RATE/TB",
    "-probesize",
    "32",
    "-analyzeduration",
    "0",
    "-i",
    "pipe:0",
  ],
  { stdin: "pipe" },
);

function stop() {
  ffplay.stdin.end();
  ffplay.kill();
  process.exit(0);
}

process.on("SIGINT", stop);
process.on("SIGTERM", stop);
ffplay.exited.then(stop);

function formatTime(timestamp: number) {
  const date = new Date(timestamp);
  const hours = String(date.getHours()).padStart(2, "0");
  const minutes = String(date.getMinutes()).padStart(2, "0");
  const seconds = String(date.getSeconds()).padStart(2, "0");
  const milliseconds = String(date.getMilliseconds()).padStart(3, "0");

  return `${hours}:${minutes}:${seconds}.${milliseconds}`;
}

function bounce(distance: number, range: number) {
  const phase = distance % (2 * range);

  return phase < range ? phase : 2 * range - phase;
}

const clock = await renderer.measure(
  String(html`<span tw="${clockTw}">${formatTime(Date.now())}</span>`),
);
const animationStart = Date.now();

function createFrame(): string {
  const time = Date.now();
  const elapsed = (time - animationStart) / 1000;
  const left = bounce(width / 2 + elapsed * speedX, width - clock.width);
  const top = bounce(height / 2 + elapsed * speedY, height - clock.height);
  const hue = (elapsed * 36) % 360;
  const angle = (elapsed * 10) % 360;

  const background = `linear-gradient(${angle}deg, hsl(${hue}, 80%, 45%) 0%, hsl(${(hue + 120) % 360}, 80%, 55%) 50%, hsl(${(hue + 240) % 360}, 80%, 35%) 100%)`;

  return String(
    html`<div tw="w-full h-full relative bg-gray-950" style="background-image: ${background}">
      <span
        tw="${clockTw} absolute"
        style="left: ${left}px; top: ${top}px; text-shadow: 0 0 10px rgb(0 0 0 / 0.5)"
        >${formatTime(time)}</span
      >
    </div>`,
  );
}

// The next frame renders while ffplay consumes the current one, and `flush()` holds the loop
// to ffplay's pace.
let pending = renderer.render(createFrame(), renderOptions);

for (let frameIndex = 1; !ffplay.killed; frameIndex++) {
  const frame = await pending;

  pending = renderer.render(createFrame(), renderOptions);
  ffplay.stdin.write(frame);
  await ffplay.stdin.flush();
  await Bun.sleep(Math.max(0, animationStart + (frameIndex * 1000) / fps - Date.now()));
}
