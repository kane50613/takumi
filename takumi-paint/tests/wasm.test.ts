import { expect, test } from "bun:test";

const wasmPath = new URL("../pkg/takumi_paint_wasm_bg.wasm", import.meta.url).pathname;

// The WebAssembly module loads once per process, so each case starts its own.
async function run(code: string): Promise<{ exitCode: number; output: string }> {
  const child = Bun.spawn(["bun", "-e", code], {
    cwd: new URL("..", import.meta.url).pathname,
    env: { ...Bun.env, WASM_PATH: wasmPath },
    stdout: "pipe",
    stderr: "pipe",
  });
  const [output, error] = await Promise.all([
    new Response(child.stdout).text(),
    new Response(child.stderr).text(),
  ]);

  return { exitCode: await child.exited, output: output + error };
}

test("createRenderer loads the binary it is given as `module`", async () => {
  const { exitCode, output } = await run(`
const { readFileSync } = await import("node:fs");
const { createRenderer } = await import("takumi-paint/no-init");
using renderer = createRenderer({ module: readFileSync(process.env.WASM_PATH) });
console.log((await renderer.paint("a")).nodes.length > 0);`);

  expect(output.trim()).toBe("true");
  expect(exitCode).toBe(0);
});

test("paint takes `module` too", async () => {
  const { exitCode, output } = await run(`
const { paint } = await import("takumi-paint/no-init");
const bytes = await Bun.file(process.env.WASM_PATH).arrayBuffer();
console.log((await paint("a", { module: async () => bytes })).nodes.length > 0);`);

  expect(output.trim()).toBe("true");
  expect(exitCode).toBe(0);
});

test("a paint with no binary asks for one", async () => {
  const { exitCode, output } = await run(`
const { createRenderer } = await import("takumi-paint/no-init");
await createRenderer().paint("a").catch((error) => console.log(error.message));`);

  expect(output).toContain("Pass its binary as `module`");
  expect(exitCode).toBe(0);
});
