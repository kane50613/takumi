// Regenerates the Unicode tables in takumi-core/src/text/variation_sequence.rs from the UCD.
// usage: bun scripts/gen-variation-sequences.mts [unicode-version]

import { readFile, writeFile } from "node:fs/promises";
import { join } from "node:path";

const version = process.argv[2] ?? "18.0.0";
const target = join(import.meta.dir, "../takumi-core/src/text/variation_sequence.rs");

async function ucd(file: string): Promise<string[]> {
  const url = `https://www.unicode.org/Public/${version}/ucd/${file}`;
  const response = await fetch(url);

  if (!response.ok) {
    throw new Error(`${url}: ${response.status}`);
  }

  return (await response.text())
    .split("\n")
    .map((line) => line.replace(/#.*/, "").trim())
    .filter((line) => line !== "");
}

function selectorIndex(selector: number): number {
  if (selector >= 0xfe00 && selector <= 0xfe0d) {
    return selector - 0xfe00;
  }

  if (selector >= 0x180b && selector <= 0x180f) {
    return selector - 0x180b + 16;
  }

  throw new Error(`unexpected variation selector U+${selector.toString(16)}`);
}

function hex(value: number, digits: number): string {
  return `0x${value.toString(16).toUpperCase().padStart(digits, "0")}`;
}

const sequences = (await ucd("StandardizedVariants.txt"))
  .map((line) => {
    const [base, selector] = line
      .split(";")[0]
      .trim()
      .split(" ")
      .map((field) => parseInt(field, 16));

    return (base << 5) | selectorIndex(selector);
  })
  .sort((a, b) => a - b);

const ideographic = new Set<number>();

for (const line of await ucd("PropList.txt")) {
  const [range, property] = line.split(";").map((field) => field.trim());

  if (property !== "Ideographic") {
    continue;
  }

  const [start, end = start] = range.split("..").map((field) => parseInt(field, 16));

  for (let code = start; code <= end; code++) {
    ideographic.add(code);
  }
}

// UTS #37 excludes an ideograph with a canonical (untagged) or `<compat>` decomposition.
const decomposable = (await ucd("UnicodeData.txt"))
  .map((line) => line.split(";"))
  .filter(([code, , , , , decomposition]) => {
    return (
      ideographic.has(parseInt(code, 16)) &&
      decomposition !== "" &&
      (!decomposition.startsWith("<") || decomposition.startsWith("<compat>"))
    );
  })
  .map(([code]) => parseInt(code, 16));

const ranges: [number, number][] = [];

for (const code of decomposable) {
  const last = ranges.at(-1);

  if (last && last[1] + 1 === code) {
    last[1] = code;
  } else {
    ranges.push([code, code]);
  }
}

const major = version.split(".")[0];
const rangeLines = ranges.map(([start, end]) => `  ${hex(start, 4)}..=${hex(end, 4)},\n`).join("");
const sequenceLines: string[] = [];

for (let index = 0; index < sequences.length; index += 8) {
  const row = sequences.slice(index, index + 8).map((sequence) => hex(sequence, 7));

  sequenceLines.push(`  ${row.join(", ")},\n`);
}

const source = (await readFile(target, "utf8"))
  .replace(
    /Unicode \d+'s `StandardizedVariants\.txt`/,
    `Unicode ${major}'s \`StandardizedVariants.txt\``,
  )
  .replace(/Unicode \d+'s `UnicodeData\.txt`/, `Unicode ${major}'s \`UnicodeData.txt\``)
  .replace(
    /const DECOMPOSABLE_IDEOGRAPHS: \[RangeInclusive<u32>; \d+\] = \[\n[^\]]*\];/,
    `const DECOMPOSABLE_IDEOGRAPHS: [RangeInclusive<u32>; ${ranges.length}] = [\n${rangeLines}];`,
  )
  .replace(
    /const STANDARDIZED_VARIATION_SEQUENCES: \[u32; \d+\] = \[\n[^\]]*\];/,
    `const STANDARDIZED_VARIATION_SEQUENCES: [u32; ${sequences.length}] = [\n${sequenceLines.join("")}];`,
  );

await writeFile(target, source);
