/**
 * Checks every translation against its English page. An outdated one is a warning, code that
 * differs is an error. A fence marked `translated` holds prose and is not compared.
 *
 * bun docs/scripts/translations.ts [--stamp <translation>]
 */
import { join, relative, resolve } from "node:path";
import { parseArgs } from "node:util";
import { i18n } from "../app/lib/i18n";
import { readPage, sourceHash } from "../app/lib/translation";

const CONTENT = join(import.meta.dir, "../content");
const LANGUAGES = i18n.languages.filter((lang) => lang !== i18n.defaultLanguage);
const SUFFIX = new RegExp(`\\.(?:${LANGUAGES.join("|")})\\.mdx$`);
const FENCE = /^([ \t]*)(`{3,}|~{3,})([^\n]*)\n([\s\S]*?)^[ \t]*\2[ \t]*$/gm;

function fences(file: string) {
  return Array.from(file.matchAll(FENCE), ([, indent, , info, body]) => ({
    translated: /(^|\s)translated(\s|$)/.test(info),
    code: body.replaceAll(new RegExp(`^${indent}`, "gm"), ""),
    lang: info.trim().split(/\s+/)[0],
  }));
}

const english = (path: string) => Bun.file(path.replace(SUFFIX, ".mdx"));

const { values } = parseArgs({ options: { stamp: { type: "string" } } });

if (values.stamp) {
  const path = resolve(values.stamp);
  const source = `source: "${sourceHash(await english(path).text())}"`;
  const text = await Bun.file(path).text();
  const stamped = /^source:.*$/m.test(text)
    ? text.replace(/^source:.*$/m, source)
    : text.replace(/\n---\n/, `\n${source}\n---\n`);
  await Bun.write(path, stamped);
  process.exit();
}

let failed = false;

function report(level: "warning" | "error", path: string, message: string) {
  failed ||= level === "error";
  console.log(`::${level} file=${relative(process.cwd(), path)}::${message}`);
}

for await (const path of new Bun.Glob("**/*.mdx").scan({ cwd: CONTENT, absolute: true })) {
  if (!SUFFIX.test(path)) {
    continue;
  }

  if (!(await english(path).exists())) {
    report("error", path, "has no English page");
    continue;
  }

  const original = await english(path).text();
  const translation = await Bun.file(path).text();
  const { source } = readPage(translation);

  if (!source) {
    report("warning", path, "has no `source`, set it with --stamp");
  } else if (source !== sourceHash(original)) {
    report("warning", path, "is older than the English page");
  }

  const expected = fences(original);
  const actual = fences(translation);

  if (expected.length !== actual.length) {
    report("error", path, `has ${actual.length} code blocks, English has ${expected.length}`);
    continue;
  }

  for (const [index, block] of actual.entries()) {
    const same = block.lang === expected[index].lang && block.code === expected[index].code;

    if (!block.translated && !same) {
      report("error", path, `code block ${index + 1} differs from the English page`);
    }
  }
}

process.exit(failed ? 1 : 0);
