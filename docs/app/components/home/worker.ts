export type Request = { width: number; height: number; columns: number };
export type Reply = { width: number; height: number; pixels: ArrayBuffer } | { error: unknown };

// Vite's development build reads `window` in every module that holds a component.
if (import.meta.env.DEV) {
  Object.assign(self, { window: self });
}

const mark = import("./mark");

async function answer({ width, height, columns }: Request): Promise<Reply> {
  const { draw } = await mark;
  const pixels = await draw(columns, { width, height, format: "raw" });

  return { width, height, pixels: pixels.slice().buffer };
}

self.addEventListener("message", async ({ data }: MessageEvent<Request>) => {
  self.postMessage(await answer(data).catch((error: unknown): Reply => ({ error })));
});
