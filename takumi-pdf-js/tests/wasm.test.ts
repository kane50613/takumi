import { expect, test } from "bun:test";

const wasmPath = new URL("../pkg/takumi_pdf_wasm_bg.wasm", import.meta.url).pathname;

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

const header = `const head = (pdf) => new TextDecoder().decode(pdf.subarray(0, 5));
const { readFileSync } = await import("node:fs");
const bytes = () => readFileSync(process.env.WASM_PATH);`;

test("createRenderer loads the binary it is given as `module`", async () => {
  const { exitCode, output } = await run(`${header}
const { createRenderer } = await import("takumi-pdf/no-init");
using renderer = createRenderer({ module: bytes() });
console.log(head(await renderer.render("<p>a</p>")));`);

  expect(output.trim()).toBe("%PDF-");
  expect(exitCode).toBe(0);
});

test("the top-level functions take `module` too", async () => {
  const { exitCode, output } = await run(`${header}
const { measure, render } = await import("takumi-pdf/no-init");
console.log(head(await render("<p>a</p>", { module: async () => bytes() })));
console.log((await measure("<div style='width:10px;height:5px'></div>")).width);`);

  expect(output.trim()).toBe("%PDF-\n10");
  expect(exitCode).toBe(0);
});

test("a render with no binary asks for one", async () => {
  const { exitCode, output } = await run(`
const { createRenderer } = await import("takumi-pdf/no-init");
await createRenderer().render("<p>a</p>").catch((error) => console.log(error.message));`);

  expect(output).toContain("Pass its binary as `module`");
  expect(exitCode).toBe(0);
});
