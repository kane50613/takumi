import { createElement } from "react";

/** A drawing for the canvas, or a file to save when `file` names one. */
export type Request = { width: number; height: number; file?: string };
export type Reply =
  | { width: number; height: number; pixels: ArrayBuffer }
  | { file: string; body: Blob }
  | { error: unknown };

// Vite's development build reads `window` in every module that holds a component.
if (import.meta.env.DEV) {
  Object.assign(self, { window: self });
}

const mark = import("./mark");

async function save(file: string, { width, height }: Request): Promise<Blob> {
  const { css, draw } = await mark;

  if (file.endsWith(".pdf")) {
    const [{ Mark }, pdf] = await Promise.all([import("../mark"), import("takumi-pdf")]);
    const bytes = await pdf.render(createElement(Mark), { viewport: { width, height }, css });

    return new Blob([bytes.slice()], { type: "application/pdf" });
  }

  if (file.endsWith(".webp")) {
    const bytes = await draw({ width, height, format: "webp" });

    return new Blob([bytes.slice()], { type: "image/webp" });
  }

  return new Blob([(await draw({ width, height, format: "png" })).slice()], { type: "image/png" });
}

async function answer(request: Request): Promise<Reply> {
  const { width, height, file } = request;

  if (file) {
    return { file, body: await save(file, request) };
  }

  const { draw } = await mark;
  const pixels = await draw({ width, height, format: "raw" });

  return { width, height, pixels: pixels.slice().buffer };
}

self.addEventListener("message", async ({ data }: MessageEvent<Request>) => {
  self.postMessage(await answer(data).catch((error: unknown): Reply => ({ error })));
});
