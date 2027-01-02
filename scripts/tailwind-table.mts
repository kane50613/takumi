// Generates the tables read by takumi-core/src/style/tw/table.rs.
import { join } from "node:path";
import { parseArgs } from "node:util";
import { __unstable__loadDesignSystem as loadDesignSystem } from "tailwindcss";
import theme from "tailwindcss/theme.css" with { type: "text" };

const { values: options } = parseArgs({
  options: { check: { type: "boolean" }, oracle: { type: "string" } },
});

const style = join(import.meta.dir, "../takumi-core/src/style");

// Themes 2.x users already draw with: colours in sRGB, a line height that children inherit as a
// length, and the generic family alone.
function withDefaults(design: Awaited<ReturnType<typeof loadDesignSystem>>) {
  for (const [key, { value }] of design.theme.entries()) {
    const hex = value.startsWith("oklch(") && Bun.color(value, "hex");
    if (hex) {
      design.theme.add(key, hex);
    } else if (/^--text-.*--line-height$/.test(key) && value.startsWith("calc(")) {
      design.theme.add(key, value.replace(/\)$/, " * 1em)"));
    } else if (/^--font-(?:sans|serif|mono)$/.test(key)) {
      const generic = { sans: "sans-serif", serif: "serif", mono: "monospace" };
      design.theme.add(key, generic[key.slice(7) as keyof typeof generic]);
    }
  }
  return design;
}

const design = withDefaults(await loadDesignSystem(theme));
const classes = design.getClassList().map(([name]) => name);
const variables = new Map<string, string>();
for (const [key, { value }] of design.theme.entries()) {
  variables.set(key, value.replace(/\s+/g, " "));
}

type AstNode = ReturnType<typeof design.candidatesToAst>[number][number];

function sortKey(name: string, compiler = design): string {
  for (const candidate of compiler.parseCandidate(name)) {
    const [rule] = compiler.compileAstNodes(candidate);
    if (rule) {
      const { count, order } = rule.propertySort;
      return [count, ...order].join(" ");
    }
  }
  throw new Error(`No sort key for ${name}`);
}

function declarations(nodes: AstNode[]): [string, string][] {
  return nodes.flatMap((node): [string, string][] => {
    if (node.kind === "declaration" && node.value !== undefined) {
      return [[node.property, node.value.trim()]];
    }
    return node.kind === "at-rule" && node.name === "@supports" ? declarations(node.nodes) : [];
  });
}

function ruleProperties(nodes: AstNode[]): string[] {
  return nodes.flatMap((node) => {
    if (node.kind === "declaration" && node.value !== undefined) {
      return [node.property];
    }
    if (node.kind === "rule" || (node.kind === "at-rule" && node.name === "@supports")) {
      return ruleProperties(node.nodes);
    }
    return [];
  });
}

function css(name: string, compiler = design, onlyRoot?: string): string | undefined {
  // rule.rs adds the breakpoints of `container`, which are in effect at render time.
  const [nodes] = compiler.candidatesToAst([name]);
  const allowed = onlyRoot
    ? (() => {
        const candidates = Array.from(compiler.parseCandidate(name)).filter(
          (candidate) => compiler.compileAstNodes(candidate).length > 0,
        );
        if (candidates.length <= 1) {
          return undefined;
        }
        return new Set(
          candidates
            .filter((candidate) => candidate.kind === "functional" && candidate.root === onlyRoot)
            .flatMap((candidate) =>
              compiler
                .compileAstNodes(candidate)
                .flatMap((rule) =>
                  rule.node.kind === "rule" ? ruleProperties(rule.node.nodes) : [],
                ),
            ),
        );
      })()
    : undefined;
  let body: string | undefined;
  for (const node of nodes ?? []) {
    if (node.kind === "at-rule" && node.name === "@property") {
      const initial = new Map(declarations(node.nodes)).get("initial-value");
      variables.set(node.params, initial ?? variables.get(node.params) ?? "");
    }
    if (node.kind === "rule" && !node.selector.endsWith("::placeholder")) {
      const values = declarations(node.nodes).filter(
        ([property]) => !allowed || allowed.has(property),
      );
      const selector = node.selector.includes("> :not(:last-child)") ? "> " : "";
      body = selector + values.map(([key, value]) => `${key}:${value}`).join(";");
    }
  }
  return body;
}

// A missing key makes Tailwind try every fallback namespace in order.
const lookup = await loadDesignSystem("");

function namespacesFor(root: string) {
  const namespaces = new Set<string>();
  function record(value: string | null, keys: string[]): null {
    if (value === "probe") {
      for (const key of keys) {
        namespaces.add(key);
      }
    }
    return null;
  }

  lookup.theme.resolve = record;
  lookup.theme.resolveWith = record;
  lookup.candidatesToAst([`${root}-probe`]);
  return namespaces;
}

// Keep synthetic theme keys out of the default classes and the oracle.
const samples = withDefaults(await loadDesignSystem(theme));
const dataTypes = `image url color percentage position bg-size length line-width number
integer ratio angle vector family-name generic-name absolute-size relative-size`.split(/\s+/);
const shadows = new Set(["shadow", "inset-shadow", "text-shadow", "drop-shadow"]);
const shadowName = /^(?:inset-|text-|drop-)?shadow-/;

interface Template {
  kinds: string[];
  sort: string;
}

function templates(root: string) {
  const rows = new Map<string, Template>();

  function add(kind: string, suffix: string, value: string, fallback?: string) {
    const name = `${root}-${suffix}`;
    const body = css(referenceFor(name), samples, root);
    if (!body?.includes(value) || body === fallback) {
      return;
    }
    const pattern = body.replaceAll(value, "{}");
    const row = rows.get(pattern);
    if (!row) {
      rows.set(pattern, { kinds: [kind], sort: sortKey(name, samples) });
    } else if (!row.kinds.includes(kind)) {
      row.kinds.push(kind);
    }
  }

  // `s` is a multiple of the spacing step, `#px` a number with that unit.
  for (const digits of ["37.25", "37"]) {
    const body = css(referenceFor(`${root}-${digits}`), samples);
    if (!body) {
      continue;
    }
    const spacing = `calc(var(--spacing) * ${digits})`;
    if (body.includes(spacing)) {
      add("s", digits, spacing);
    } else {
      const unit = ["%", "deg", "px", "ms", ""].find((unit) => body.includes(digits + unit));
      if (unit !== undefined) {
        add("#" + unit, digits, digits + unit);
      }
    }
    break;
  }
  add("f", "13/37", "calc(13 / 37 * 100%)");
  add("r", "13/37", "13/37");
  add("p", "37%", "37%");

  // Tailwind inlines each shadow so it can replace the colour inside it.
  const namespaces = namespacesFor(root);
  if (shadows.has(root)) {
    namespaces.delete(`--${root}`);
    add(`--${root}`, "[sample]", "sample");
  }
  // The table uses --spacing for space and --color for shadow colours.
  for (const key of namespaces) {
    if (key === "--space" || key.endsWith("-shadow-color")) {
      continue;
    }
    const suffix = `probe${key}`;
    samples.theme.add(`${key}-${suffix}`, "1px");
    add(key, suffix, `var(${key}-${suffix})`);
  }

  const variable = "var(--sample)";
  const fallback = css(`${root}-[${variable}]`, samples)?.replaceAll(variable, "sample");
  for (const type of dataTypes) {
    add(type, `[${type}:sample]`, "sample", fallback);
  }
  add("family-name", "[sample]", "sample", fallback);
  add("*", `[${variable}]`, variable);
  if (root === "max-w") {
    // Takumi 2.x resolves a custom container width before a spacing token of the same name.
    for (const { kinds } of rows.values()) {
      const at = kinds.indexOf("--container");
      if (at !== -1) {
        kinds.unshift(...kinds.splice(at, 1));
      }
    }
  }
  return rows;
}

function row(name: string, kinds: string[], sort: string, body: string) {
  const selector = body.startsWith("> ") ? "> " : "";
  const declarations = body
    .slice(selector.length)
    .split(";")
    .map((text) => {
      const colon = text.indexOf(":");
      return { property: text.slice(0, colon), value: text.slice(colon + 1) };
    })
    // The value browsers without `@supports` get comes first.
    .filter(({ property }, at, all) => !all.slice(at + 1).some((d) => d.property === property));
  return { name, kinds, sort, selector, declarations };
}

type Row = ReturnType<typeof row>;

const rows: Row[] = [];
const byRoot = new Map<string, Map<string, Template>>();
for (const root of design.utilities.keys("functional")) {
  if (root.startsWith("-")) {
    continue;
  }
  const patterns = templates(root);
  byRoot.set(root, patterns);
  const negative = design.utilities.has("-" + root, "functional") ? ["-"] : [];
  for (const [body, { kinds, sort }] of patterns) {
    rows.push(row(root, [...negative, ...kinds], sort, body));
  }
}

function themeValue(kind: string, value: string) {
  if (kind === "--color" && ["current", "inherit", "transparent"].includes(value)) {
    return value === "current" ? "currentcolor" : value;
  }
  const key = `${kind}-${value}`;
  return variables.has(key) ? `var(${key})` : undefined;
}

// Named values need a literal row when the compiler adds declarations, as for text-lg.
function hasTemplate(name: string, body: string) {
  for (const candidate of design.parseCandidate(name)) {
    if (candidate.kind !== "functional" || candidate.value?.kind !== "named") {
      continue;
    }
    const { value, fraction } = candidate.value;
    const root = candidate.root.replace(/^-/, "");
    for (const [pattern, { kinds }] of byRoot.get(root) ?? []) {
      if (fraction && (kinds.includes("f") || kinds.includes("r"))) {
        return true;
      }
      if (
        !fraction &&
        /^\d+(\.\d+)?$/.test(value) &&
        kinds.some((kind) => /^(s|#.*)$/.test(kind))
      ) {
        return true;
      }
      if ((value === "px" && kinds.includes("s")) || (value.endsWith("%") && kinds.includes("p"))) {
        return true;
      }
      for (const kind of kinds) {
        const css = themeValue(kind, value);
        if (!css) {
          continue;
        }
        const replacement = name.startsWith("-") ? `calc(${css} * -1)` : css;
        if (pattern.replaceAll("{}", replacement) === body) {
          return true;
        }
      }
    }
  }
  return false;
}

// These utilities compile but are absent from Tailwind's class list.
const names = new Set([
  ...design.utilities.keys("static"),
  ...byRoot.keys(),
  ...classes,
  "@container-size",
  "filter-none",
  "backdrop-filter-none",
]);
// Keep the 2.x meanings by asking the compiler for the corresponding CSS.
function referenceFor(name: string) {
  const clamp = /^line-clamp-(none|[1-9]\d*)$/.exec(name);
  if (clamp) {
    return `[line-clamp:${clamp[1]}]`;
  }
  if (/^rounded(?:-[trblse]{1,2})?-full$/.test(name)) {
    return name.replace(/full$/, "[9999px]");
  }
  return name;
}

for (const name of names) {
  const body = css(referenceFor(name));
  // The reader writes a shadow of the theme from its variable.
  const isThemeShadow = shadowName.test(name) && variables.has(`--${name}`);
  if (body && !isThemeShadow && !hasTemplate(name, body)) {
    rows.push(row(name, [], sortKey(name), body));
  }
}

const propertyTable = await Bun.file(join(style, "declaration/property_table.rs")).text();
// Keep the transition variables even though Takumi does not draw transitions.
const known = new Set(["--tw-duration", "--tw-ease"]);
// The reader puts these into the shadows it writes.
for (const shadow of shadows) {
  known.add(`--tw-${shadow}-color`).add(`--tw-${shadow}-alpha`);
}
const properties = propertyTable.slice(propertyTable.indexOf("define_style! {"));
for (const [name] of properties.matchAll(/(?<=^ +)[a-z_0-9]+(?=: )/gm)) {
  known.add(name.replaceAll("_", "-").replace(/^webkit-/, "-webkit-"));
}

// A utility can affect a property through several levels of var() references.
const byProperty = Map.groupBy(
  rows.flatMap((row) => row.declarations),
  (d) => d.property,
);
for (const property of known) {
  for (const { value } of byProperty.get(property) ?? []) {
    for (const [key] of value.matchAll(/(?<=var\()--tw-[\w-]+/g)) {
      known.add(key);
    }
  }
}
// Where each property sorts, and the fixed value many utilities give it.
const propertyOrder = new Map<string, string>();
const sharedValues = new Map<string, string>();
// Arbitrary properties sort alongside the utilities that set them.
for (const property of known) {
  const [, index] = sortKey(`[${property}:initial]`).split(" ");
  if (index) {
    propertyOrder.set(property, index);
  }
}
const visible = rows.filter((row) => row.declarations.some((d) => known.has(d.property)));

// The reader has one slot per property, which a row reads as `=property`.
function shareValues() {
  const fixed = visible.flatMap((row) => row.declarations).filter((d) => !d.value.includes("{}"));
  for (const [property, declarations] of Map.groupBy(fixed, (d) => d.property)) {
    let best = 0;
    let shared = "";
    for (const [value, uses] of Map.groupBy(declarations, (d) => d.value)) {
      const size = value.length * uses.length;
      if (size > best) {
        shared = value;
        best = size;
      }
    }
    if (best > property.length + shared.length) {
      sharedValues.set(property, shared);
    }
  }
}

// `object-contain` and `object-cover` are one row, `object` with the keywords `=contain` and
// `=cover`. A keyword that differs from its CSS holds it after a colon, `_` standing for a space.
function withKeywords(rows: Row[]): Row[] {
  const groups = new Map<string, Row>();
  const uses = new Map<string, number>();
  const key = (root: string, { sort, selector }: Row, declarations: Row["declarations"]) =>
    [root, sort, selector, ...declarations.map((d) => `${d.property}:${d.value}`)].join();

  // The rows a literal one could be a keyword of, for each root its name has.
  function candidates(row: Row) {
    const [{ value }] = row.declarations;
    if (row.kinds.length || row.name.startsWith("-")) {
      return [];
    }
    return Array.from(row.name.matchAll(/-/g), ({ index }) => {
      const root = row.name.slice(0, index);
      const name = row.name.slice(index + 1);
      // `text-lg` reads the variables of its name, and `object-contain` has one value.
      const isNamed = row.declarations.every((d) => d.value.includes(`--${row.name}`));
      const isPlain =
        !/[_{]|var\(|^$/.test(value) && row.declarations.every((d) => d.value === value);
      if (!isNamed && !isPlain) {
        return [];
      }
      const declarations = row.declarations.map((d) => ({
        property: d.property,
        value: isNamed ? d.value.replaceAll(`--${row.name}`, `--${root}-{}`) : "{}",
      }));
      const css = value.replaceAll(" ", "_");
      const keyword = isNamed || name === css ? `=${name}` : `=${name}:${css}`;
      return [{ root, declarations, keyword, id: key(root, row, declarations) }];
    })
      .flat()
      .reverse();
  }

  for (const row of rows) {
    const isPlain = row.declarations.every((d) => d.value === "{}");
    if (isPlain && row.kinds.length && !row.kinds.some((kind) => kind.endsWith("color"))) {
      groups.set(key(row.name, row, row.declarations), row);
    }
    for (const { id } of candidates(row)) {
      uses.set(id, (uses.get(id) ?? 0) + 1);
    }
  }
  return rows.filter((row) => {
    // A row that takes other values goes first, then the one with the most keywords.
    const count = ({ id }: { id: string }) => (groups.has(id) ? Infinity : (uses.get(id) ?? 0));
    const [best] = candidates(row).sort((a, b) => count(b) - count(a));
    if (best === undefined || count(best) < 2) {
      return true;
    }
    const group = groups.get(best.id);
    if (group) {
      group.kinds.push(best.keyword);
      return false;
    }
    row.name = best.root;
    row.kinds = [best.keyword];
    row.declarations = best.declarations;
    groups.set(best.id, row);
    return true;
  });
}

// What the reader finds without a row: lengths every sizing utility takes, and `-top-full` from the
// `full` of `top`.
function isDerived(row: Row, positives: Map<string, Row[]>): boolean {
  if (!row.name.startsWith("-") || row.kinds.length) {
    return false;
  }
  return Array.from(row.name.matchAll(/(?<!^)-/g)).some(({ index }) => {
    const name = row.name.slice(index + 1);
    return positives.get(row.name.slice(1, index))?.some(({ kinds, declarations }) => {
      const keyword = kinds.find((kind) => kind.startsWith(`=${name}:`));
      const value = keyword?.slice(name.length + 2) ?? (name === "full" && "100%");
      return (
        kinds.includes("-") &&
        (keyword !== undefined || kinds.includes("s")) &&
        declarations.every((d, at) => d.property === row.declarations[at]?.property) &&
        row.declarations.every((d) => d.value === `-${value}` || !d.value.startsWith("-"))
      );
    });
  });
}

function withoutDerived(rows: Row[]): Row[] {
  const lengths = /^=(?:full:100%|auto|prose:65ch|([dsl]v[wh]):100\1)$/;
  for (const row of rows) {
    if (row.kinds.includes("s")) {
      row.kinds = row.kinds.filter((kind) => kind !== "f" && !lengths.test(kind));
    }
  }
  const positives = Map.groupBy(rows, (row) => row.name);
  return rows.filter((row) => !isDerived(row, positives));
}

// What table.rs reads from the declarations of a row without a sort key of its own.
function derivedSort({ declarations }: Row): string {
  const order = declarations.map(({ property }) => propertyOrder.get(property));
  const indices = new Set(order.filter((index) => index !== undefined).map(Number));
  return [declarations.length, ...[...indices].sort((a, b) => a - b)].join(" ");
}

function utilityLines() {
  return withoutDerived(withKeywords(visible)).map((row) => {
    const css = row.declarations.map(({ property, value }) =>
      sharedValues.get(property) === value
        ? "=" + shortened(property)
        : `${shortened(property)}:${shortened(value)}`,
    );
    const columns = [row.name, row.kinds.join(" "), row.selector + css.join(";")];
    if (row.sort !== derivedSort(row)) {
      columns.push(row.sort);
    }
    return columns.join("\t");
  });
}

// Every variable of Tailwind's own starts with `--tw-`. `$blur` is the name of one, as in
// `var($blur, 0)`, and elsewhere in a value `var(--tw-blur)`.
function shortened(css: string): string {
  return css
    .replace(/^--tw-/, "$")
    .replace(/var\(--tw-([\w-]+)\)/g, "$$$1")
    .replaceAll("var(--tw-", "var($$");
}

// A property has where it sorts and its shared value after its initial value. The shades of a
// colour are one row of six hexadecimal digits each.
function columns(name: string, ...rest: (string | undefined)[]): string {
  return [shortened(name), ...rest.map((column) => shortened(column ?? ""))].join("\t").trimEnd();
}

function variableLines() {
  const lines: string[] = [];
  const properties = new Set([...propertyOrder.keys(), ...sharedValues.keys()]);
  const shades = new Map<string, string[]>();
  for (const [key, value] of variables) {
    const [, color] = /^(--color-[a-z]+)-\d+$/.exec(key) ?? [];
    if (color) {
      shades.set(color, [...(shades.get(color) ?? []), value.slice(1)]);
    } else if (!properties.has(key) && !value.startsWith("--theme(")) {
      lines.push(columns(key, value));
    }
  }
  for (const property of properties) {
    lines.push(
      columns(
        property,
        variables.get(property),
        propertyOrder.get(property),
        sharedValues.get(property),
      ),
    );
  }
  for (const [color, components] of shades) {
    lines.push(`${color}\t${components.join("")}`);
  }
  return lines;
}

async function writeTable(name: string, rows: string[]) {
  const file = Bun.file(join(style, "tw", name));
  const contents = rows.sort().join("\n") + "\n";
  if (!options.check) {
    await Bun.write(file, contents);
  } else if (!(await file.exists()) || !Buffer.from(contents).equals(await file.bytes())) {
    console.error(`${name} differs`);
    process.exitCode = 1;
  }
}

async function writeOracle(directory: string) {
  // One shade exercises each colour utility without repeating the whole palette.
  const colors = design.theme.namespace("--color");
  const cases = new Map<string, string>();
  const themeValues = new Map<string, string>();
  for (const [key, { value }] of design.theme.entries()) {
    themeValues.set(key, value);
  }
  for (const name of classes) {
    const shade = name.split("-").slice(-2).join("-");
    if (colors.has(shade) && shade !== "red-500") {
      continue;
    }
    const css = design
      .candidatesToCss([referenceFor(name)])[0]
      ?.replace(/calc\(([\d.]+) \* -1\)/g, "-$1");
    if (css) {
      // Include just the part of the theme this rule reads.
      const keys = new Set<string>();
      const collect = (source: string) => {
        for (const [key] of source.matchAll(/(?<=var\()--[\w-]+/g)) {
          if (themeValues.has(key)) {
            keys.add(key);
          }
        }
      };
      collect(css);
      const defaults = [];
      for (const key of keys) {
        const value = themeValues.get(key);
        if (value !== undefined) {
          collect(value);
          defaults.push(`${key}:${value};`);
        }
      }
      cases.set(name, defaults.length ? `:root{${defaults.join("")}}\n${css}` : css);
    }
  }
  const order = design
    .getClassOrder([...cases.keys()])
    .sort(([, a], [, b]) => Number(a) - Number(b));
  const lines = [...cases].map(([name, css]) => JSON.stringify([name, referenceFor(name), css]));
  await Bun.write(join(directory, "oracle.jsonl"), lines.join("\n") + "\n");
  await Bun.write(join(directory, "order.txt"), order.map(([name]) => name).join("\n"));
}

function variantLines() {
  const lines: string[] = [];
  for (const { name, selectors } of design.getVariants()) {
    const variant = design.variants.get(name);
    if (
      !variant ||
      variant.order === design.variants.get("min")?.order ||
      name.startsWith("@") ||
      name === "max"
    ) {
      continue;
    }
    const prefix = `${name}\t${variant.order}\t`;
    if (variant.kind === "compound") {
      // A compound wraps a selector. The marker in group and peer may have a name.
      const [selector] = selectors({ value: "[&:probe]" });
      if (selector) {
        const pattern = selector
          .replace(`:where(.${name}):probe`, "{marker}")
          .replace("*:probe", "{}");
        lines.push(prefix + "~" + pattern);
      }
    } else if (variant.kind === "functional") {
      const [bracket] = selectors({ value: "[probe]" });
      const [named] = selectors({ value: "probe" });
      if (bracket) {
        const pattern = bracket.replace("probe", "{}");
        lines.push(
          prefix +
            pattern +
            (named && named !== bracket ? "\t" + named.replace("probe", "{}") : ""),
        );
      }
    } else {
      const [selector] = selectors({});
      if (selector && !selector.includes("::") && !selector.startsWith("@starting-style")) {
        lines.push(prefix + selector.replace(/^@media .*? { (&:.*) }$/, "$1"));
      } else if (name === "before" || name === "after") {
        const rule = design.candidatesToAst([`${name}:block`])[0]?.[0];
        if (rule?.kind === "rule") {
          lines.push(prefix + "&" + rule.selector.slice(rule.selector.indexOf("::")));
        }
      }
    }
  }
  return lines;
}

await writeTable("variants.txt", variantLines());

const keyframes = Array.from(theme.matchAll(/^  @keyframes [^]*?^  }/gm), ([rule]) =>
  rule.replace(/^  /gm, ""),
);
await writeTable("keyframes.css", [keyframes.join("\n\n")]);
shareValues();
await writeTable("utilities.txt", utilityLines());
await writeTable("variables.txt", variableLines());
if (options.oracle) {
  await writeOracle(options.oracle);
}
