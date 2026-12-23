import { createElement } from "react";

export type Request =
  | { id: number; width: number; height: number; as: "pixels" }
  | { id: number; width: number; height: number; as: "file"; type: string };
export type Reply = { id: number; width: number; height: number; body: ArrayBuffer | Blob };

// Vite's development build reads `window` in every module that holds a component.
if (import.meta.env.DEV) {
  Object.assign(self, { window: self });
}

const mark = import("./mark");

async function file({ width, height, type }: Extract<Request, { as: "file" }>) {
  const { Mark, css, draw } = await mark;

  if (type === "application/pdf") {
    const pdf = await import("takumi-pdf");

    return pdf.render(createElement(Mark), { viewport: { width, height }, css });
  }

  return type === "image/webp"
    ? draw({ width, height, format: "webp" })
    : draw({ width, height, format: "png" });
}

self.addEventListener("message", async ({ data }: MessageEvent<Request>) => {
  const { id, width, height } = data;

  if (data.as === "file") {
    const body = new Blob([(await file(data)).slice()], { type: data.type });

    self.postMessage({ id, width, height, body } satisfies Reply);
    return;
  }

  const { draw } = await mark;
  const pixels = await draw({ width, height, format: "raw" });

  self.postMessage({ id, width, height, body: pixels.slice().buffer } satisfies Reply);
});
