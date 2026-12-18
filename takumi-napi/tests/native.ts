import type { Renderer, RenderOptions } from "../index";

/** The output and warnings of a job `renderer` runs on `source`, which fetches nothing. */
export async function renderNative(
  renderer: Renderer,
  source: unknown,
  options: RenderOptions = {},
): Promise<{ output: Buffer; warnings: { code: string; message: string }[] }> {
  const job = renderer.begin(source, options, { fetch: false, fallbacks: false }, "image");

  try {
    for (;;) {
      const outcome = await renderer.step(job, {}, []);

      if ("error" in outcome) {
        throw outcome.error;
      }

      if ("output" in outcome) {
        if (!Buffer.isBuffer(outcome.output)) {
          throw new TypeError("The job gave no image");
        }

        return { output: outcome.output, warnings: outcome.warnings };
      }
    }
  } finally {
    renderer.closeJob(job);
  }
}
