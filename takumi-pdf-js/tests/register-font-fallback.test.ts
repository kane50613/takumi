import { expect, test } from "bun:test";
import { join } from "node:path";

test("registering a font leaves the backend fallback to the render after it", () => {
  // Loading the fallback installs it for the lifetime of the module.
  const { exitCode, stdout, stderr } = Bun.spawnSync({
    cmd: [process.execPath, join(import.meta.dir, "register-font-fallback.ts")],
  });
  expect(exitCode, stderr.toString()).toBe(0);
  expect(stderr.toString()).toBe("");
  expect(JSON.parse(stdout.toString())).toEqual([
    { code: "backend-fallback", message: expect.stringContaining("native unavailable") },
  ]);
});
