import { readdirSync, symlinkSync } from "node:fs";
import { type Loaded, loadedFile, type Recording } from "./replay";

const out = process.env.OUT ?? "/out";
process.chdir(out);
symlinkSync("/etc/passwd", "planted.txt");
symlinkSync("/etc", "planted");
const rows: { pixels: number; html: string }[] = [];
const calls: Recording[] = [];
const versions = new Set<string>();
const signatures = new Map<unknown, RegExp>([
  ["png", /^\x89PNG\r\n.\n/],
  ["jpeg", /^\xff\xd8\xff/],
  ["webp", /^RIFF[^]{4}WEBP/],
]);
function check(ok: boolean, message: string) {
  if (!ok) {
    console.error(JSON.stringify(message));
    process.exitCode = 1;
  }
}
function run(cmd: string[], input?: Buffer, release?: string) {
  const result = Bun.spawnSync(cmd, {
    stdin: input ?? "ignore",
    timeout: 20000,
    killSignal: "SIGKILL",
    env: { ...process.env, RELEASE: release ?? "" },
  });
  if (!result.success && !(cmd[0] === "compare" && result.exitCode === 1)) {
    throw new Error(`${cmd[0]} ${result.signalCode ?? result.exitCode} ${result.stderr}`);
  }
  return result;
}
async function draw(id: string, call: Recording, release?: string) {
  const format = call.options.format ?? "png";
  const signature = call.pdf ? /^%PDF-/ : signatures.get(format);
  if (!signature) {
    throw new Error(`Format ${format} is not compared`);
  }
  const { stdout, stderr } = run(
    [process.execPath, "--no-install", import.meta.dir + "/replay.ts"],
    Buffer.from(JSON.stringify(call)),
    release,
  );
  const prefix = id + (release ? "-npm" : "-pr");
  if (!signature.test(stdout.toString("latin1", 0, 16))) {
    throw new Error(`Output is not ${call.pdf ? "pdf" : format}`);
  }
  const { name, version, files }: Loaded = await Bun.file(loadedFile).json();
  versions.add(`${release ? "npm" : "PR"}: ${name} ${version} from ${files.join(", ")}`);
  if (call.pdf) {
    run(["pdftoppm", "-r", "96", "-png", "-", prefix], stdout);
  } else {
    run(["convert", format + ":-", prefix + "-1.png"], stdout);
  }
  const pages = readdirSync(".")
    .filter((f) => f.startsWith(prefix + "-"))
    .sort();
  if (!pages.length) {
    throw new Error("No pages");
  }
  return { pages, files, warnings: stderr.toString().trim().split("\n").filter(Boolean) };
}
function identify(file: string, format: string): string {
  return run(["convert", file, "-format", format, "info:"]).stdout.toString();
}
async function compare(id: string, call: Recording) {
  const old = await draw(id, call, process.env.RELEASE ?? "/release");
  const next = await draw(id, call);
  if (next.files.some((file) => old.files.includes(file))) {
    throw new Error("Both versions are the same file");
  }
  for (const warning of next.warnings) {
    const index = old.warnings.indexOf(warning);
    check(index >= 0, `${id} new warning: ${warning}`);
    if (index >= 0) {
      old.warnings.splice(index, 1);
    }
  }
  for (let i = 0; i < Math.max(old.pages.length, next.pages.length); i++) {
    const a = old.pages[i],
      b = next.pages[i];
    const page = `${id} page ${i + 1}`;
    const [oldSize, nextSize] = [a, b].map((f) => f && identify(f, "%wx%h"));
    if (b) {
      check(Number(identify(b, "%k")) > 1, page + " is blank");
    }
    const diff = `${id}-diff-${i}.png`;
    const pixels =
      a && b && oldSize === nextSize
        ? parseFloat(run(["compare", "-metric", "AE", a, b, diff]).stderr.toString())
        : Infinity;
    check(!Number.isNaN(pixels), page + " comparison failed");
    if (pixels !== 0) {
      const pictures = [a, b, Number.isFinite(pixels) && diff]
        .map((f) => (f ? `<img src="${f}">` : "<span>Missing</span>"))
        .join("");
      rows.push({
        pixels,
        html: `<p>${page} · ${Number.isFinite(pixels) ? pixels + " pixels" : `${oldSize ?? "no page"} became ${nextSize ?? "no page"}`}</p><section>${pictures}</section>`,
      });
    }
  }
}

const inputs: Recording[][] = await Bun.stdin.json();
check(inputs.length > 0, "Empty manifest");
for (const [i, group] of inputs.entries()) {
  check(group.length > 0, `Template ${i + 1} did not record`);
  for (const [j, call] of group.entries()) {
    const id = `${i + 1}-${j + 1}`;
    try {
      await compare(id, call);
      calls.push(call);
    } catch (error) {
      check(false, `${id}: ${error}`);
    }
  }
}
await Bun.write(
  "index.html",
  `<!doctype html><meta charset=utf-8><style>body{font:16px system-ui}section{display:grid;grid-template-columns:repeat(3,1fr);gap:8px}img{width:100%}</style>
<h1>npm / PR / Difference</h1>${
    rows
      .sort((a, b) => b.pixels - a.pixels || 0)
      .map((r) => r.html)
      .join("") || "No pixel changes"
  }`,
);
console.log([...versions].join("\n"));
console.log(`${calls.length} renders, ${rows.length} changed pages`);
await Bun.write((process.env.TMPDIR ?? "/tmp") + "/recordings.json", JSON.stringify(calls));
