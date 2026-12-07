import { existsSync, readdirSync, readFileSync, statSync } from "node:fs";
import { join, relative, resolve } from "node:path";

interface CliOptions {
  suites: string[] | null;
  filter: string | null;
  saveBaseline: string | null;
  baseline: string | null;
  reportBaseline: string | null;
  quick: boolean;
  napi: boolean;
  list: boolean;
  help: boolean;
}

interface BenchEntry {
  id: string;
  currentNs: number;
  baselineNs: number | null;
}

const ROOT_DIR = resolve(import.meta.dirname, "..");
const CRITERION_DIR = join(ROOT_DIR, "target", "criterion");
const BENCH_PACKAGES = ["takumi", "takumi-pdf"];

const SUITE_TO_GROUP: Record<string, string> = {
  images: "pdf_images",
  pagination: "pdf_pagination",
};

function suiteGroupFilter(suites: string[] | null): Set<string> | null {
  if (!suites) return null;
  return new Set(suites.map((suite) => SUITE_TO_GROUP[suite] ?? suite));
}

function printHelp(): void {
  console.log(`Usage: bun scripts/bench.mts [options]

Build and run Takumi's full-LTO Criterion benchmark suites and compare against a
saved Criterion baseline.

Options:
  --save-baseline <name>  Save results under Criterion baseline <name>
  --baseline <name>       Compare results against Criterion baseline <name>
  --report <name>         Print comparison table from target/criterion without running
  --suite <a,b,...>       Only build and run named benchmark binaries
  --filter <regex>        Pass a Criterion filter regex to each benchmark binary
  --quick                 Use shorter sampling (0.5s warmup, 2s measure, 20 samples)
  --napi                  Also run the takumi-napi JavaScript benchmark gate
  --list                  List available Rust benchmark suites and exit
  -h, --help              Show this help message

Examples:
  bun run bench --save-baseline before --quick
  bun run bench --baseline before --quick
  bun run bench --suite canvas,gradient --baseline before
  bun run bench --report before`);
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null;
}

function parseArgs(argv: string[]): CliOptions {
  const options: CliOptions = {
    suites: null,
    filter: null,
    saveBaseline: null,
    baseline: null,
    reportBaseline: null,
    quick: false,
    napi: false,
    list: false,
    help: false,
  };

  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    const next = (): string => {
      const value = argv[i + 1];
      if (!value || value.startsWith("-")) {
        throw new Error(`Missing value for ${arg}`);
      }
      i += 1;
      return value;
    };

    switch (arg) {
      case "--save-baseline":
        options.saveBaseline = next();
        break;
      case "--baseline":
        options.baseline = next();
        break;
      case "--report":
        options.reportBaseline = next();
        break;
      case "--suite":
      case "--suites":
        options.suites = next()
          .split(",")
          .map((item) => item.trim())
          .filter((item) => item.length > 0);
        break;
      case "--filter":
        options.filter = next();
        break;
      case "--quick":
        options.quick = true;
        break;
      case "--napi":
        options.napi = true;
        break;
      case "--list":
        options.list = true;
        break;
      case "-h":
      case "--help":
        options.help = true;
        break;
      default:
        throw new Error(`Unknown option: ${arg}`);
    }
  }

  if (options.saveBaseline && options.baseline) {
    throw new Error("--save-baseline and --baseline cannot be combined");
  }

  return options;
}

function discoverSuitesFromDisk(): Map<string, string> {
  const suites = new Map<string, string>();
  for (const pkg of BENCH_PACKAGES) {
    const benchesDir = join(ROOT_DIR, pkg, "benches");
    if (!existsSync(benchesDir)) continue;
    for (const file of readdirSync(benchesDir).sort()) {
      if (!file.endsWith(".rs") || file === "common.rs") continue;
      suites.set(file.slice(0, -3), pkg);
    }
  }
  return suites;
}

function buildBenchBinaries(selected: Map<string, string>): Map<string, string> {
  const packages = new Set(selected.values());
  const args = ["bench", "--locked", "--no-run", "--message-format=json"];

  for (const pkg of packages) {
    args.push("-p", pkg);
  }
  for (const suite of selected.keys()) {
    args.push("--bench", suite);
  }

  console.log(
    `Building ${selected.size} benchmark ${selected.size === 1 ? "binary" : "binaries"} (${[...selected.keys()].join(", ")})...`,
  );

  const proc = Bun.spawnSync(["cargo", ...args], {
    cwd: ROOT_DIR,
    stdout: "pipe",
    stderr: "inherit",
  });

  if (proc.exitCode !== 0) {
    process.exit(proc.exitCode ?? 1);
  }

  const binaries = new Map<string, string>();
  const lines = proc.stdout.toString().split(/\r?\n/);

  for (const line of lines) {
    if (!line.startsWith("{")) continue;
    let parsed: unknown;
    try {
      parsed = JSON.parse(line);
    } catch {
      continue;
    }
    if (!isRecord(parsed)) continue;
    const target = isRecord(parsed.target) ? parsed.target : null;
    const name = target?.name;
    const kinds = target?.kind;
    if (
      parsed.reason === "compiler-artifact" &&
      typeof parsed.executable === "string" &&
      typeof name === "string" &&
      Array.isArray(kinds) &&
      kinds.includes("bench") &&
      selected.has(name)
    ) {
      binaries.set(name, parsed.executable);
    }
  }

  for (const suite of selected.keys()) {
    if (!binaries.has(suite)) {
      throw new Error(`Failed to locate compiled binary for suite "${suite}"`);
    }
  }

  return binaries;
}

function readEstimateNs(estimatesPath: string): number | null {
  if (!existsSync(estimatesPath)) return null;
  let parsed: unknown;
  try {
    parsed = JSON.parse(readFileSync(estimatesPath, "utf8"));
  } catch {
    return null;
  }
  if (!isRecord(parsed)) return null;
  const median = isRecord(parsed.median) ? parsed.median.point_estimate : undefined;
  if (typeof median === "number" && Number.isFinite(median)) {
    return median;
  }
  const mean = isRecord(parsed.mean) ? parsed.mean.point_estimate : undefined;
  if (typeof mean === "number" && Number.isFinite(mean)) {
    return mean;
  }
  return null;
}

function readBenchmarkId(benchmarkPath: string): string | null {
  if (!existsSync(benchmarkPath)) return null;
  let parsed: unknown;
  try {
    parsed = JSON.parse(readFileSync(benchmarkPath, "utf8"));
  } catch {
    return null;
  }
  if (!isRecord(parsed)) return null;
  return typeof parsed.full_id === "string" && parsed.full_id.length > 0 ? parsed.full_id : null;
}

function snapshotEstimateMtimes(slot: string): Map<string, bigint> {
  const mtimes = new Map<string, bigint>();
  if (!existsSync(CRITERION_DIR)) return mtimes;

  const walk = (dir: string): void => {
    const items = readdirSync(dir);
    const estimatePath = join(dir, slot, "estimates.json");
    if (existsSync(estimatePath)) {
      mtimes.set(estimatePath, statSync(estimatePath, { bigint: true }).mtimeNs);
      return;
    }

    for (const item of items) {
      if (item === "report" || item === "change") continue;
      const child = join(dir, item);
      if (statSync(child).isDirectory()) {
        walk(child);
      }
    }
  };

  walk(CRITERION_DIR);
  return mtimes;
}

function collectCriterionResults(
  currentSlot: string,
  baselineSlot: string | null,
  suitePrefixFilter: Set<string> | null,
  filterPattern: RegExp | null,
  beforeMtimes: Map<string, bigint> | null,
): BenchEntry[] {
  if (!existsSync(CRITERION_DIR)) return [];
  const entries: BenchEntry[] = [];

  const walk = (dir: string): void => {
    const items = readdirSync(dir);
    const currentPath = join(dir, currentSlot, "estimates.json");
    if (existsSync(currentPath)) {
      if (beforeMtimes !== null) {
        const afterMtime = statSync(currentPath, { bigint: true }).mtimeNs;
        if (beforeMtimes.get(currentPath) === afterMtime) {
          return;
        }
      }
      const rel = relative(CRITERION_DIR, dir).split("\\").join("/");
      const id = readBenchmarkId(join(dir, currentSlot, "benchmark.json")) ?? rel;
      const group = id.split("/")[0] ?? id;
      if (
        (!suitePrefixFilter || suitePrefixFilter.has(group)) &&
        (!filterPattern || filterPattern.test(id))
      ) {
        const currentNs = readEstimateNs(currentPath);
        if (currentNs !== null) {
          const baselineNs = baselineSlot
            ? readEstimateNs(join(dir, baselineSlot, "estimates.json"))
            : null;
          entries.push({ id, currentNs, baselineNs });
        }
      }
      return;
    }

    for (const item of items) {
      if (item === "report" || item === "change") continue;
      const child = join(dir, item);
      if (statSync(child).isDirectory()) {
        walk(child);
      }
    }
  };

  walk(CRITERION_DIR);
  entries.sort((a, b) => a.id.localeCompare(b.id));
  return entries;
}

function formatDuration(ns: number): string {
  if (ns >= 1e9) return `${(ns / 1e9).toFixed(2).padStart(7)} s `;
  if (ns >= 1e6) return `${(ns / 1e6).toFixed(2).padStart(7)} ms`;
  if (ns >= 1e3) return `${(ns / 1e3).toFixed(2).padStart(7)} us`;
  return `${ns.toFixed(1).padStart(7)} ns`;
}

function printSummary(entries: BenchEntry[], baselineName: string | null): void {
  if (entries.length === 0) {
    console.log("No Criterion estimates found in target/criterion.");
    return;
  }

  console.log("");
  if (baselineName) {
    console.log(`=== Summary vs baseline "${baselineName}" ===`);
  } else {
    console.log("=== Summary ===");
  }

  const width = Math.max(40, ...entries.map((entry) => entry.id.length));
  let logSpeedupSum = 0;
  let comparedCount = 0;

  for (const entry of entries) {
    const label = entry.id.padEnd(width);
    if (baselineName && entry.baselineNs !== null && entry.currentNs > 0) {
      const speedup = entry.baselineNs / entry.currentNs;
      const pct = ((entry.currentNs - entry.baselineNs) / entry.baselineNs) * 100;
      const sign = pct >= 0 ? "+" : "";
      logSpeedupSum += Math.log(speedup);
      comparedCount += 1;
      console.log(
        `  ${label}  ${formatDuration(entry.baselineNs)} -> ${formatDuration(entry.currentNs)}  ${speedup.toFixed(2).padStart(6)}x (${sign}${pct.toFixed(1)}%)`,
      );
    } else {
      console.log(`  ${label}  ${formatDuration(entry.currentNs)}`);
    }
  }

  if (baselineName && comparedCount > 0) {
    const geomean = Math.exp(logSpeedupSum / comparedCount);
    console.log(
      `\nCompared ${comparedCount} benchmarks — geometric mean speedup: ${geomean.toFixed(2)}x`,
    );
  }
}

function compileReportFilter(pattern: string): RegExp {
  let source = pattern;
  let flags = "";
  let leadingFlags = /^\(\?([a-zA-Z-]+)\)/.exec(source);
  while (leadingFlags) {
    source = source.slice(leadingFlags[0].length);
    let enabled = true;
    for (const ch of leadingFlags[1] ?? "") {
      if (ch === "-") {
        enabled = false;
      } else if (ch === "i" || ch === "m" || ch === "s") {
        if (enabled) {
          if (!flags.includes(ch)) flags += ch;
        } else {
          flags = flags.replaceAll(ch, "");
        }
      } else if (enabled || ch !== "x") {
        throw new Error(
          `Unsupported inline regex flag "${enabled ? "" : "-"}${ch}" in --report --filter "${pattern}"`,
        );
      }
    }
    leadingFlags = /^\(\?([a-zA-Z-]+)\)/.exec(source);
  }
  return new RegExp(source, flags);
}

function main(): void {
  const options = parseArgs(process.argv.slice(2));
  if (options.help) {
    printHelp();
    return;
  }

  const allSuites = discoverSuitesFromDisk();
  if (options.list) {
    for (const [name, pkg] of allSuites) {
      console.log(`${name.padEnd(20)} (${pkg})`);
    }
    return;
  }

  if (options.reportBaseline) {
    const filterPattern = options.filter ? compileReportFilter(options.filter) : null;
    const entries = collectCriterionResults(
      "new",
      options.reportBaseline,
      suiteGroupFilter(options.suites),
      filterPattern,
      null,
    );
    printSummary(entries, options.reportBaseline);
    return;
  }

  const selected = new Map<string, string>();
  if (options.suites) {
    for (const name of options.suites) {
      const pkg = allSuites.get(name);
      if (!pkg) {
        throw new Error(`Unknown suite "${name}". Available: ${[...allSuites.keys()].join(", ")}`);
      }
      selected.set(name, pkg);
    }
  } else {
    for (const [name, pkg] of allSuites) {
      selected.set(name, pkg);
    }
  }

  const binaries = buildBenchBinaries(selected);
  const criterionArgs = ["--bench", "--noplot"];
  if (options.quick) {
    criterionArgs.push("--warm-up-time", "0.5", "--measurement-time", "2", "--sample-size", "20");
  }
  if (options.saveBaseline) {
    criterionArgs.push("--save-baseline", options.saveBaseline);
  } else if (options.baseline) {
    criterionArgs.push("--baseline", options.baseline);
  }
  if (options.filter) {
    criterionArgs.push(options.filter);
  }

  const currentSlot = options.saveBaseline ?? "new";
  const beforeMtimes = snapshotEstimateMtimes(currentSlot);
  const benchEnv = { ...process.env, CRITERION_HOME: CRITERION_DIR };

  for (const [name, binary] of binaries) {
    console.log(`\n=== ${name} ===`);
    const result = Bun.spawnSync([binary, ...criterionArgs], {
      cwd: ROOT_DIR,
      env: benchEnv,
      stdout: "inherit",
      stderr: "inherit",
    });
    if (result.exitCode !== 0) {
      process.exit(result.exitCode ?? 1);
    }
  }

  const entries = collectCriterionResults(
    currentSlot,
    options.baseline,
    suiteGroupFilter(options.suites),
    null,
    beforeMtimes,
  );
  printSummary(entries, options.baseline);

  if (options.napi) {
    console.log("\n=== takumi-napi ===");
    const napi = Bun.spawnSync(["bun", "run", "--filter", "./takumi-napi", "bench"], {
      cwd: ROOT_DIR,
      stdout: "inherit",
      stderr: "inherit",
    });
    if (napi.exitCode !== 0) {
      process.exit(napi.exitCode ?? 1);
    }
  }
}

main();
