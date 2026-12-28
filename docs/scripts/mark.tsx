// Draws the pictures the site shows of its own output.
import { join } from "node:path";
import { render, renderSvg } from "takumi-js";
import { type GoogleFontFamily, googleFonts } from "takumi-js/helpers";
import { draw } from "../app/components/home/mark";

const at = (file: string) => join(import.meta.dirname, "../public", file);

/** What the home page shows before its own renderer has loaded. */
const mark = await draw(3, { width: 1200, height: 630 });
await Bun.write(at("home/mark.webp"), await new Bun.Image(mark).webp({ lossless: true }).bytes());

/** What the first sample in the docs draws. */
await Bun.write(
  at("images/docs/hello.png"),
  await render(
    `<h1 tw="size-full m-0 flex items-center justify-center bg-amber-300 text-9xl">Hello</h1>`,
    { width: 1200, height: 630 },
  ),
);

/** The name in other scripts, for the panel on the home page. */
const SCRIPTS: { words: string; color: string; fonts: GoogleFontFamily[] }[] = [
  {
    words: "匠 たくみ 타쿠미 טאקומי ტაკუმი ታኩሚ",
    color: "#0e0e0e",
    fonts: [
      "Noto Sans JP",
      "Noto Sans KR",
      "Heebo",
      "Noto Sans Georgian",
      "Noto Sans Ethiopic",
    ].map(heavy),
  },
  {
    words: "تاكومي ताकुमी Такуми তাকুমি టకుమి",
    color: "#0e0e0e",
    fonts: ["Cairo", "Poppins", "Geologica", "Noto Sans Bengali", "Noto Sans Telugu"].map(heavy),
  },
  {
    words: "ทาคุมิ Τακούμι 匠人 Տակումի તાકુમી",
    color: "#0e0e0e",
    fonts: ["Kanit", "Geologica", "Noto Sans TC", "Noto Sans Armenian", "Noto Sans Gujarati"].map(
      heavy,
    ),
  },
];

function heavy(name: string): GoogleFontFamily {
  return { name, weight: 900 };
}

for (const [row, { words, color, fonts }] of SCRIPTS.entries()) {
  await Bun.write(
    at(`home/scripts-${row + 1}.svg`),
    await renderSvg(
      <p
        style={{
          margin: 0,
          paddingRight: 60,
          color,
          fontSize: 200,
          fontWeight: 900,
          lineHeight: 1.9,
          whiteSpace: "nowrap",
        }}
      >
        {words}
      </p>,
      { fonts: googleFonts(fonts) },
    ),
  );
}
