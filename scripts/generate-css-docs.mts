#!/usr/bin/env bun
/**
 * Generates:
 *   1. Root `CSS.md` (<= 8 KB), copied into npm packages during `prepack` (`--copy`)
 *      and verified in packed tarballs (`--check-packed`).
 *   2. `docs/content/docs/reference/css-properties.mdx` (two-column human-readable reference).
 *
 * Source of truth: `takumi css --json` (derived directly from `takumi-core`).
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
const DOCS_MDX_REL = "docs/content/docs/reference/css-properties.mdx";
const DOCS_MDX_PATH = join(ROOT_DIR, DOCS_MDX_REL);
const MAX_CSS_MD_BYTES = 8192;
const FOLD_VALUES_THRESHOLD = 110;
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

function escapeMdxText(text: string): string {
  return text
    .split(/(`[^`]*`)/g)
    .map((part, idx) => {
      if (idx % 2 === 1) {
        return part.replaceAll("|", "\\|");
      }
      return part
        .replaceAll("|", "\\|")
        .replaceAll("<", "&lt;")
        .replaceAll(">", "&gt;")
        .replaceAll("{", "\\{")
        .replaceAll("}", "\\}");
    })
    .join("");
}

function codeList(items: string[]): string {
  return items.map((item) => `\`${item.replaceAll("|", "\\|")}\``).join(", ");
}

function formatMdxValues(values: string): string {
  if (values.length <= FOLD_VALUES_THRESHOLD) {
    return escapeMdxText(values);
  }
  const items = values.split(", ");
  if (items.length < 10) {
    return escapeMdxText(values);
  }
  const preview = escapeMdxText(items.slice(0, 5).join(", "));
  const full = escapeMdxText(values);
  return `${preview} <details><summary>All ${items.length} values</summary>${full}</details>`;
}

function formatMdxDetails(prop: PropertyEntry): string {
  const sentences: string[] = [];

  if (prop.logical_ltr_rtl) {
    const [ltr, rtl] = prop.logical_ltr_rtl;
    sentences.push(`Same as \`${ltr}\` in LTR and \`${rtl}\` in RTL.`);
  } else if (prop.kind === "shorthand" && prop.sets.length === 1) {
    const isLogical = prop.name.includes("block") || prop.name.includes("inline");
    sentences.push(
      isLogical
        ? `Same as \`${prop.sets[0]}\` in horizontal text.`
        : `Same as \`${prop.sets[0]}\`.`,
    );
  } else if (prop.kind === "shorthand" && prop.sets.length > 1) {
    if (prop.sets.length <= 4) {
      sentences.push(`Shorthand for ${codeList(prop.sets)}.`);
    } else {
      sentences.push(`Shorthand setting ${prop.sets.length} longhands.`);
    }
  }

  if (prop.initial) {
    const init = `\`${prop.initial.replaceAll("|", "\\|")}\``;
    sentences.push(prop.inherited ? `Default ${init}, inherited.` : `Default ${init}.`);
  }

  if (prop.aliases.length > 0) {
    sentences.push(`Also accepts ${codeList(prop.aliases)}.`);
  }

  if (prop.note) {
    sentences.push(escapeMdxText(prop.note));
  }

  return sentences.join(" ");
}

const GROUP_EXAMPLES: Record<string, string[]> = {
  layout: ["See [Tables](/docs/tables) for HTML table layout details.", ""],
  fragmentation: ["Only [PDF pagination](/docs/pdf/pagination) reads these.", ""],
  border: [
    "### `corner-shape`",
    "",
    "Shapes each corner with a superellipse curve instead of a plain circle.",
    "",
    "![Rendered comparison of corner-shape: round, squircle, bevel, scoop, and notch](/images/docs/css-corner-shape.png)",
    "",
    "```css",
    ".squircle { border-radius: 28px; corner-shape: squircle; }",
    ".bevel    { border-radius: 28px; corner-shape: bevel; }",
    ".scoop    { border-radius: 28px; corner-shape: scoop; }",
    "```",
    "",
  ],
  typography: [
    "### `text-fit`",
    "",
    "Scales font size automatically so a headline grows or shrinks to fit its container width.",
    "",
    "![Rendered comparison of default text, text-fit: grow, and text-fit: shrink](/images/docs/css-text-fit.png)",
    "",
    "```css",
    ".hero-fit { text-fit: grow; }",
    ".tight    { text-fit: shrink; }",
    "```",
    "",
  ],
};

function renderDocsMdx(cat: CssCatalog): string {
  const lines: string[] = [
    "---",
    "title: CSS Properties",
    "description: Every CSS property, value, at-rule, selector, unit, and function supported by Takumi, generated directly from the engine.",
    "---",
    "",
    "{/* Generated by scripts/generate-css-docs.mts from `takumi css --json`. Do not edit by hand. */}",
    "",
    `Takumi supports **${cat.properties.length} CSS properties** directly from \`takumi-core\` ${cat.engine_version}, the same table that parses your CSS. Notes appear only where Takumi differs from a browser.`,
    "",
    "From a terminal, run `takumi css <name>` (for example `takumi css box-shadow`, `takumi css grid`, or `takumi css backdrop-blur`) or `takumi css --json`.",
    "",
    "- Every property accepts `initial`, `inherit`, `unset`, `revert`, `revert-layer`, and `revert-rule`, plus custom properties (`--name`) with `var()`.",
    "- Write kebab-case in CSS stylesheets or camelCase in JSX `style` objects (`boxShadow`). Standard vendor prefixes are stripped automatically.",
    "- `box-sizing` defaults to `border-box` here rather than `content-box`, and layout is `horizontal-tb` only.",
    "- Unsupported properties and unparseable values are skipped while the rest of the rule still applies. Unsupported at-rules are skipped along with their contents.",
    "- Unsupported properties typically warn. Vendor-prefixed properties and properties with no effect in a static render (such as `transition`, `cursor`, and `scroll-behavior`) are skipped quietly, as is a bad value when a valid fallback appears in the same rule. Use [`onWarning`](/docs/reference/render#collect-warnings) to collect warnings, or inspect `ignoredDeclarations` in [a paint tree](/docs/paint) or [`takumi paint`](/docs/cli/paint#write-json).",
    "",
    "## At-rules",
    "",
    "| At-rule | Support |",
    "| :------ | :------ |",
  ];

  for (const rule of cat.at_rules) {
    let body: string;
    if (rule.supported) {
      body = rule.note
        ? `${escapeMdxText(rule.summary)}. ${escapeMdxText(rule.note)}`
        : `${escapeMdxText(rule.summary)}.`;
    } else if (rule.note) {
      body =
        rule.summary.toLowerCase() === "not supported"
          ? `**Not supported.** ${escapeMdxText(rule.note)}`
          : `**Partial.** ${escapeMdxText(rule.note)}`;
    } else {
      body = "**Not supported.**";
    }
    lines.push(`| \`${rule.name}\` | ${body} |`);
  }

  lines.push("", "## Selectors", "", "| Selector | Support |", "| :------- | :------ |");

  for (const sel of cat.selectors) {
    const left = codeList(sel.name.split(", "));
    const body = sel.supported
      ? escapeMdxText(sel.note)
      : `**Not supported.** ${escapeMdxText(sel.note)}`;
    lines.push(`| ${left} | ${body} |`);
  }

  lines.push(
    "",
    "## Units",
    "",
    "Only `0` can omit its unit. A node tree has no `<html>` element, so `rem` stays `16px` regardless of the outermost node's `fontSize`. Full HTML documents follow `<html>`, and Rust can set the root font size via `Viewport::with_font_size` (JS options have no equivalent).",
    "",
    "| Category | Units |",
    "| :------- | :---- |",
  );

  for (const group of cat.units) {
    const unitsList = codeList(group.units);
    const body =
      group.units.length > 12
        ? `${codeList(group.units.slice(0, 8))} <details><summary>All ${group.units.length} units</summary>${unitsList}</details>${escapeMdxText(group.note)}`
        : `${unitsList}<br />${escapeMdxText(group.note)}`;
    lines.push(`| ${escapeMdxText(group.category)} | ${body} |`);
  }

  lines.push("", "## Functions", "", "| Category | Functions |", "| :------- | :-------- |");

  for (const group of cat.functions) {
    const fnList = codeList(group.functions);
    const body =
      group.functions.length > 12
        ? `${codeList(group.functions.slice(0, 8))} <details><summary>All ${group.functions.length} functions</summary>${fnList}</details>${escapeMdxText(group.note)}`
        : `${fnList}<br />${escapeMdxText(group.note)}`;
    lines.push(`| ${escapeMdxText(group.category)} | ${body} |`);
  }

  const unsupFns = cat.unsupported_functions
    .map((u) => `\`${u.name}\` (use ${escapeMdxText(u.nearest)})`)
    .join(", ");
  lines.push(`| Not supported | ${unsupFns} |`);

  const groups = new Map<string, { slug: string; title: string; props: PropertyEntry[] }>();
  for (const prop of cat.properties) {
    const existing = groups.get(prop.group);
    if (existing) {
      existing.props.push(prop);
    } else {
      groups.set(prop.group, { slug: prop.group, title: prop.group_title, props: [prop] });
    }
  }

  for (const { slug, title, props } of groups.values()) {
    lines.push("", `## ${title}`, "");
    const example = GROUP_EXAMPLES[slug];
    if (example) {
      lines.push(...example);
    }
    lines.push("| Property | Values & details |", "| :------- | :--------------- |");
    for (const prop of props) {
      const propCell = `<span id="${prop.name}" />\`${prop.name}\``;
      const valText = formatMdxValues(prop.values);
      const detailText = formatMdxDetails(prop);
      const sep = valText.endsWith("</details>") ? "" : "<br />";
      const rightCell = detailText ? `${valText}${sep}${detailText}` : valText;
      lines.push(`| ${propCell} | ${rightCell} |`);
    }
  }

  return formatMarkdown(DOCS_MDX_REL, `${lines.join("\n").trimEnd()}\n`);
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
    only: { type: "string" },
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

const targets: Array<{ rel: string; full: string; content: string }> = [];
if (!values.only || values.only === "npm") {
  targets.push({ rel: "CSS.md", full: ROOT_CSS_MD, content: renderCompactCssMd(cat) });
}
if (!values.only || values.only === "docs") {
  targets.push({ rel: DOCS_MDX_REL, full: DOCS_MDX_PATH, content: renderDocsMdx(cat) });
}

let stale = false;
for (const target of targets) {
  const current = existsSync(target.full) ? readFileSync(target.full, "utf8") : null;
  if (values.check) {
    if (current !== target.content) {
      console.error(`Out of date: ${target.rel} (run \`bun scripts/generate-css-docs.mts\`)`);
      stale = true;
    }
  } else {
    if (current !== target.content) {
      await Bun.write(target.full, target.content);
    }
    console.log(`Wrote ${target.rel} (${Buffer.byteLength(target.content, "utf8")} bytes)`);
  }
}

if (values.check) {
  if (stale) {
    process.exit(1);
  }
  console.log("CSS docs up to date.");
}
