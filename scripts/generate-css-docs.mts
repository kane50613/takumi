#!/usr/bin/env bun
/**
 * Generates the compact root `CSS.md` reference directly from `takumi css --json`,
 * copies it into npm packages at pack time (`--copy`), and checks freshness (`--check`)
 * and packed tarballs (`--check-packed`).
 */
import { copyFileSync, existsSync, readFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { parseArgs } from "node:util";

interface PropertyEntry {
  name: string;
  camel_name: string;
  group: string;
  group_title: string;
  kind: "longhand" | "shorthand" | "all";
  inherited: boolean;
  initial: string | null;
  values: string;
  tokens: string[];
  aliases: string[];
  sets: string[];
  logical_ltr_rtl: [string, string] | null;
  note: string | null;
  example: string | null;
}

interface AtRuleEntry {
  name: string;
  supported: boolean;
  summary: string;
  note: string | null;
  example: string | null;
}

interface SelectorEntry {
  name: string;
  category: string;
  supported: boolean;
  note: string;
}

interface UnitGroup {
  category: string;
  units: string[];
  note: string;
}

interface FunctionGroup {
  category: string;
  functions: string[];
  note: string;
}

interface UnsupportedHint {
  name: string;
  nearest: string;
  note: string;
}

interface CssCatalog {
  engine_version: string;
  properties: PropertyEntry[];
  at_rules: AtRuleEntry[];
  selectors: SelectorEntry[];
  units: UnitGroup[];
  functions: FunctionGroup[];
  unsupported_functions: UnsupportedHint[];
  general_notes: string[];
}

const ROOT_DIR = resolve(dirname(import.meta.filename), "..");
const ROOT_CSS_MD = join(ROOT_DIR, "CSS.md");
const MAX_CSS_MD_BYTES = 8192;
const NPM_PACKAGE_DIRS = ["takumi-js", "takumi-napi", "takumi-wasm", "takumi-cli/npm"] as const;

const FULL_VALUE_PROPERTIES = new Set([
  "display",
  "list-style-type",
  "text-wrap",
  "justify-content",
  "align-items",
  "position",
  "filter",
  "transform",
  "contain",
  "container-type",
  "corner-shape",
]);

function loadCatalog(binPath?: string): CssCatalog {
  const cmd = binPath
    ? [binPath, "css", "--json"]
    : ["cargo", "run", "--quiet", "-p", "takumi-cli", "--", "css", "--json"];
  const result = Bun.spawnSync(cmd, {
    cwd: ROOT_DIR,
    stdout: "pipe",
    stderr: "pipe",
  });
  if (result.exitCode !== 0) {
    throw new Error(`Failed to run ${cmd.join(" ")}: ${result.stderr.toString()}`);
  }
  return JSON.parse(result.stdout.toString()) as CssCatalog;
}

function formatMarkdown(relPath: string, content: string): string {
  const result = Bun.spawnSync(["bun", "fmt", "--no-script", `--stdin-filepath=${relPath}`], {
    cwd: ROOT_DIR,
    stdin: Buffer.from(content, "utf8"),
    stdout: "pipe",
    stderr: "pipe",
  });
  if (result.exitCode !== 0) {
    throw new Error(`bun fmt failed for ${relPath}: ${result.stderr.toString()}`);
  }
  return result.stdout.toString();
}

function compactValueList(values: string): string {
  return values
    .replaceAll("quoted text", "<string>")
    .replaceAll("url(...)", "url()")
    .replaceAll("numbers", "<number>")
    .replaceAll(", ", " ");
}

function compactAnnotation(prop: PropertyEntry): string | null {
  if (prop.name === "backdrop-filter") {
    return "same as filter";
  }
  if (FULL_VALUE_PROPERTIES.has(prop.name)) {
    const vals = compactValueList(prop.values);
    if (prop.name === "position") {
      return `${vals} (sticky: in flow, no scroll)`;
    }
    if (prop.name === "transform") {
      return `${vals} (3D: z=0/scale3d/rotateZ/2D matrix3d; no rotateX/Y/3d/perspective)`;
    }
    if (prop.name === "contain") {
      return `${vals} (no size/inline-size/strict)`;
    }
    return vals;
  }
  switch (prop.name) {
    case "box-sizing":
      return "default border-box (not content-box)";
    case "overflow":
      return "auto/scroll clip like hidden";
    case "gap":
      return "alias grid-gap";
    case "grid-template-columns":
      return "tracks repeat() minmax() subgrid";
    case "clip-path":
      return "shapes/path() HTML; url() SVG";
    case "-webkit-text-stroke":
      return "use for text-stroke (+paint-order: stroke)";
    case "hyphens":
      return "soft hyphens (&shy;) only";
    case "text-fit":
      return "none|grow|shrink [consistent|per-line|per-line-all] [%]";
    default:
      return null;
  }
}

function renderCompactCssMd(cat: CssCatalog): string {
  const supportedRules = cat.at_rules.filter((r) => r.supported).map((r) => r.name);
  const allUnits = cat.units
    .flatMap((g) => g.units)
    .filter((u) => !/^[sl]v/.test(u) && !/^dv(w|i|b|min|max)$/.test(u));
  const mathFns =
    cat.functions.find((g) => g.category === "Math")?.functions.map((f) => f.replace("()", "")) ??
    [];
  const colorFns =
    cat.functions.find((g) => g.category === "Colour")?.functions.map((f) => f.replace("()", "")) ??
    [];
  const formStates =
    cat.selectors.find((s) => s.category === "form-states")?.name.replaceAll(", ", " ") ?? "";

  const lines: string[] = [
    `# Takumi CSS (${cat.properties.length} properties)`,
    "",
    `From takumi-core ${cat.engine_version}, the same table that parses your CSS. Use kebab-case or camelCase; run \`takumi css <name>\` for details.`,
    "",
    "- Globals: initial inherit unset revert revert-layer revert-rule `--*` var() (prefixes stripped).",
    `- At-rules: ${supportedRules.join(" ")} (@supports: decls; @container: size; @page: PDF). No @counter-style; @import: Tailwind v4 (JS/WASM), local/data: (CLI).`,
    `- Selectors: basic & :is() :where() :not() :has() :nth-child(An+B of S) :lang() :dir() :scope ::before ::after; attrs (${formStates}). No match: :hover :focus :active :visited ::first-line ::first-letter ::placeholder ::marker ::selection.`,
    `- Units: ${allUnits.join(" ")} (+sv*/lv*/dv*).`,
    `- Functions: math (${mathFns.join(" ")}), color (${colorFns.join(" ")}), gradients, attr() (content only); see filter/transform below. No env().`,
    "- No: backdrop-blur (backdrop-filter: blur()), text-stroke (-webkit-text-stroke), writing-mode (horizontal-tb), columns/column-count (grid/flex), transition* (silent; use @keyframes+animation).",
    "",
  ];

  const groups = new Map<string, PropertyEntry[]>();
  for (const prop of cat.properties) {
    const list = groups.get(prop.group_title) ?? [];
    list.push(prop);
    groups.set(prop.group_title, list);
  }

  for (const [title, props] of groups) {
    lines.push(`## ${title.split(" & ")[0]}`, "");
    for (const prop of props) {
      const extra = compactAnnotation(prop);
      lines.push(extra ? `${prop.name}: ${extra}` : prop.name);
    }
    lines.push("");
  }

  const content = formatMarkdown("CSS.md", `${lines.join("\n").trimEnd()}\n`);
  const bytes = Buffer.byteLength(content, "utf8");
  if (bytes > MAX_CSS_MD_BYTES) {
    throw new Error(
      `Generated CSS.md is ${bytes} bytes, exceeding the ${MAX_CSS_MD_BYTES}-byte limit.`,
    );
  }
  return content;
}

function copyToPackages(dirs: string[]): void {
  if (!existsSync(ROOT_CSS_MD)) {
    throw new Error(`Missing ${ROOT_CSS_MD}. Run \`bun scripts/generate-css-docs.mts\` first.`);
  }
  const targets = dirs.length > 0 ? dirs : ["."];
  for (const dir of targets) {
    const dest = resolve(dir, "CSS.md");
    copyFileSync(ROOT_CSS_MD, dest);
  }
}

function checkPacked(): void {
  for (const relDir of NPM_PACKAGE_DIRS) {
    const pkgDir = join(ROOT_DIR, relDir);
    const result = Bun.spawnSync(["bun", "pm", "pack", "--dry-run"], {
      cwd: pkgDir,
      stdout: "pipe",
      stderr: "pipe",
    });
    const combined = `${result.stdout.toString()}\n${result.stderr.toString()}`;
    if (result.exitCode !== 0) {
      throw new Error(`bun pm pack --dry-run failed in ${relDir}:\n${combined}`);
    }
    if (!/(?:^|\s)CSS\.md$/m.test(combined)) {
      throw new Error(`Packed ${relDir} does not include CSS.md:\n${combined}`);
    }
    console.log(`Packed check OK: ${relDir} includes CSS.md`);
  }
}

const { values, positionals } = parseArgs({
  options: {
    check: { type: "boolean", default: false },
    copy: { type: "boolean", default: false },
    "check-packed": { type: "boolean", default: false },
    bin: { type: "string" },
  },
  allowPositionals: true,
});

if (values.copy) {
  copyToPackages(positionals);
  process.exit(0);
}

if (values["check-packed"]) {
  checkPacked();
  process.exit(0);
}

const binPath = values.bin ?? process.env.TAKUMI_BIN;
const cat = loadCatalog(binPath);
const cssMd = renderCompactCssMd(cat);
const bytes = Buffer.byteLength(cssMd, "utf8");

const current = existsSync(ROOT_CSS_MD) ? readFileSync(ROOT_CSS_MD, "utf8") : null;
if (values.check) {
  if (current !== cssMd) {
    console.error("Out of date: CSS.md (run `bun scripts/generate-css-docs.mts`)");
    process.exit(1);
  }
  console.log(`CSS docs up to date (CSS.md = ${bytes} bytes).`);
} else {
  if (current !== cssMd) {
    await Bun.write(ROOT_CSS_MD, cssMd);
  }
  console.log(`Wrote CSS.md (${bytes} bytes)`);
}
