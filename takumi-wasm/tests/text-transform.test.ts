import { afterAll, describe, expect, test } from "bun:test";
import { Renderer } from "../bundlers/node";

const renderer = new Renderer();

afterAll(() => renderer.free());

/** The text of each run `html` lays out into. */
async function runsOf(html: string): Promise<string[]> {
  const texts: string[] = [];
  const visit = (node: Awaited<ReturnType<Renderer["measure"]>>) => {
    texts.push(...node.runs.map((run) => run.text));
    node.children.forEach(visit);
  };

  visit(await renderer.measure(html, { width: 800, height: 200 }));

  return texts;
}

describe("text the host case maps and segments", () => {
  test("uppercases under a language's own rules", async () => {
    expect(
      await runsOf(`<p lang="tr" style="text-transform: uppercase">istanbul ılık</p>`),
    ).toEqual(["İSTANBUL ILIK"]);
    expect(await runsOf(`<p style="text-transform: uppercase">straße ﬁne</p>`)).toEqual([
      "STRASSE FINE",
    ]);
    expect(
      await runsOf(`<p lang="el" style="text-transform: uppercase">Ελληνικά άέήίόύώ</p>`),
    ).toEqual(["ΕΛΛΗΝΙΚΑ ΑΕΗΪΟΫΩ"]);
  });

  test("lowercases a final sigma", async () => {
    expect(await runsOf(`<p style="text-transform: lowercase">ΟΔΟΣ ΣΟΦΟΣ</p>`)).toEqual([
      "οδος σοφος",
    ]);
  });

  test("capitalizes each word with its titlecase letter", async () => {
    expect(
      await runsOf(`<p style="text-transform: capitalize">ǆungla ᾳδω ﬁne ბავშვი o'neil</p>`),
    ).toEqual(["ǅungla ᾼδω ﬁne ბავშვი O'neil"]);
    expect(
      await runsOf(`<p style="text-transform: capitalize">𝔞bc déjà o’neil ǆungla</p>`),
    ).toEqual(["𝔞bc Déjà O’neil ǅungla"]);
  });

  test("breaks anywhere only between grapheme clusters", async () => {
    expect(await runsOf(`<p style="width: 1px; line-break: anywhere">abc</p>`)).toEqual([
      "a",
      "b",
      "c",
    ]);
    expect(await runsOf(`<p style="width: 1px; line-break: anywhere">🪐be\u0301c👩‍👩‍👧xy</p>`)).toEqual(
      ["🪐", "b", "e\u0301", "c", "👩‍👩‍👧", "x", "y"],
    );
  });
});
