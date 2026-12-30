// node sweep.mjs <old dir> <new dir> [filter]: draws every case with both builds in turn, prints what got slower or larger.
// A dir holds node_modules/@takumi-rs/core. `old old` is the control and should report no regressions.
import { createRequire } from "node:module";
import { resolve } from "node:path";
import { cpus } from "node:os";
import cases from "./native-scenes.cjs";
const load = (d) => createRequire(resolve(d, "x.js"))("@takumi-rs/core").Renderer;
const [, , a, b, only = ""] = process.argv;

const A = new (load(a))(),
  B = new (load(b))();
const now = () => performance.now();
async function pair(k, n) {
  const [node, o] = cases[k];

  const ta = [],
    tb = [];
  let sa, sb;
  for (let i = 0; i < n + 2; i++) {
    const go = async (r, t) => {
      const s = now();
      const x = await r.render(node, o);
      t.push(now() - s);
      return x.length;
    };
    if (i & 1) {
      sa = await go(A, ta);
      sb = await go(B, tb);
    } else {
      sb = await go(B, tb);
      sa = await go(A, ta);
    }
  }
  const q = (t) => t.slice(2).sort((x, y) => x - y)[n >> 2];
  return { a: q(ta), b: q(tb), sa, sb };
}
const start = now(),
  slow = [],
  big = [],
  bad = [];
let faster = 0,
  count = 0;
for (const k in cases) {
  if (!k.includes(only)) {
    continue;
  }
  count++;
  try {
    let r = await pair(k, 8);
    if (r.sb > r.sa * 1.05 && r.sb > r.sa + 300) {
      big.push(`${k}: ${r.sa} -> ${r.sb} bytes`);
    }
    if (r.b > r.a * 1.12 && r.b > r.a + 0.1) {
      r = await pair(k, 40);
      if (r.b > r.a * 1.12 && r.b > r.a + 0.1) {
        slow.push([r.b / r.a, `${k}: ${r.a.toFixed(2)} -> ${r.b.toFixed(2)} ms`]);
      }
    } else if (r.a > r.b * 1.12) {
      faster++;
    }
  } catch (e) {
    bad.push(`${k}: ${String(e).slice(0, 90)}`);
  }
}
slow.sort((x, y) => y[0] - x[0]);
console.log(
  `${count} cases, ${faster} faster, ${slow.length} slower, ${big.length} larger, ${bad.length} failed, ${((now() - start) / 1000).toFixed(0)} s on ${cpus()[0].model}`,
);
for (const [r, s] of slow) {
  console.log(`slower x${r.toFixed(2)}  ${s}`);
}
for (const s of big) {
  console.log(`larger  ${s}`);
}
for (const s of bad) {
  console.log(`failed  ${s}`);
}

if (bad.length) {
  process.exitCode = 1;
}
