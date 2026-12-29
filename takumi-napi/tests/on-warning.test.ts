import { expect, test } from "bun:test";
import { join } from "node:path";
import { testWarnings, testRasterWarnings } from "../../takumi-bindings-js/tests/on-warning";
import { Renderer, type PreparedSource } from "../src/export";

const renderer = new Renderer();
const size = { width: 24, height: 24 };

testWarnings((source, options) => renderer.render(source, { ...size, ...options }));

testRasterWarnings<PreparedSource>(renderer);

test("four workers keep animation callbacks and console warnings apart", () => {
  const { exitCode, stderr } = Bun.spawnSync({
    cmd: [process.execPath, join(import.meta.dir, "animation-warnings.ts")],
    env: { ...process.env, RAYON_NUM_THREADS: "4" },
  });
  const printed = stderr.toString();
  expect(exitCode, printed).toBe(0);
  expect(printed).not.toContain("captured");
  for (const tag of ["still", "movie"]) {
    const lines = printed.split("\n").filter((line) => line.includes(tag + "-"));
    expect(lines.filter((line) => line.includes("class-" + tag))).toHaveLength(12);
    expect(lines.filter((line) => line.includes("image-" + tag))).toHaveLength(12);
  }
});
