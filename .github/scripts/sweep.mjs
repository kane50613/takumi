// node sweep.mjs <old dir> <new dir> [filter] [pictures.json]: draws every case with both builds in turn, prints what got slower or larger.
// A dir holds node_modules/@takumi-rs/core. `old old` is the control and should report no regressions.
// The JSON file adds whole pictures, a node tree under each name.
import { readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { resolve } from "node:path";
import { cpus } from "node:os";
import scenes from "./native-scenes.cjs";
const { cases } = scenes;
const [, , oldDir, newDir, filter = "", pictures] = process.argv;
if (pictures) {
  for (const [name, node] of Object.entries(JSON.parse(readFileSync(pictures, "utf8")))) {
    for (const format of ["raw", "png"]) {
      cases[`picture ${name} ${format}`] = [node, { width: 1200, height: 630, format }];
    }
  }
}
function load(directory) {
  const { Renderer } = createRequire(resolve(directory, "x.js"))("@takumi-rs/core");
  return new Renderer();
}
const baseline = load(oldDir);
const candidate = load(newDir);
async function measure([node, options], samples) {
  const before = { renderer: baseline, times: [] };
  const after = { renderer: candidate, times: [] };
  const order = [before, after];
  // Alternate the first renderer and discard two warmups per build.
  for (let round = 0; round < samples + 2; round++) {
    for (const build of order.reverse()) {
      const start = performance.now();
      const bytes = await build.renderer.render(node, options);
      if (round >= 2) {
        build.times.push(performance.now() - start);
      }
      build.size = bytes.length;
    }
  }
  const quartile = ({ times }) => times.sort((left, right) => left - right)[samples / 4];
  const oldTime = quartile(before);
  const newTime = quartile(after);
  return {
    oldTime,
    newTime,
    oldSize: before.size,
    newSize: after.size,
    slower: newTime > oldTime * 1.12 && newTime > oldTime + 0.1,
  };
}
const start = performance.now();
const slow = [],
  larger = [],
  failed = [];
let faster = 0;
const names = Object.keys(cases).filter((name) => name.includes(filter));
for (const name of names) {
  try {
    const scene = cases[name];
    const first = await measure(scene, 8);
    if (first.newSize > first.oldSize * 1.05 && first.newSize > first.oldSize + 300) {
      larger.push(`larger  ${name}: ${first.oldSize} -> ${first.newSize} bytes`);
    }
    if (first.slower) {
      const { oldTime, newTime, slower } = await measure(scene, 40);
      if (slower) {
        const ratio = newTime / oldTime;
        slow.push({
          ratio,
          line: `slower x${ratio.toFixed(2)}  ${name}: ${oldTime.toFixed(2)} -> ${newTime.toFixed(2)} ms`,
        });
      }
    } else if (first.oldTime > first.newTime * 1.12) {
      faster++;
    }
  } catch (error) {
    failed.push(`failed  ${name}: ${String(error).slice(0, 90)}`);
  }
}
const seconds = ((performance.now() - start) / 1000).toFixed(0);
console.log(
  `${names.length} cases, ${faster} faster, ${slow.length} slower, ${larger.length} larger, ${failed.length} failed, ${seconds} s on ${cpus()[0].model}`,
);
slow.sort((left, right) => right.ratio - left.ratio);
for (const line of [...slow.map((result) => result.line), ...larger, ...failed]) {
  console.log(line);
}
if (failed.length) {
  process.exitCode = 1;
}
