import { mkdir } from "node:fs/promises";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { write } from "bun";
import { TailwindCard, UnoCard } from "./card";
import { compileTailwindStylesheet } from "./tailwind-compile";
import { compileUnoStylesheet } from "./unocss-compile";
import { render } from "takumi-js";

const width = 1200;
const height = 630;

const sourceDir = dirname(fileURLToPath(import.meta.url));
const outputDir = join(sourceDir, "..", "output");

await mkdir(outputDir, { recursive: true });

const stylesheets = [
  {
    Card: TailwindCard,
    css: await compileTailwindStylesheet(sourceDir),
    imageName: "tailwind-stylesheets.png",
    libraryName: "Tailwind CSS",
    outputName: "tailwind.generated.css",
    title: "Compiled stylesheets",
    description:
      "Tailwind compiles the JSX classes to CSS, and Takumi applies it through the css option.",
  },
  {
    Card: UnoCard,
    css: await compileUnoStylesheet(sourceDir),
    imageName: "unocss-stylesheets.png",
    libraryName: "UnoCSS",
    outputName: "unocss.generated.css",
    title: "Generated utilities",
    description:
      "UnoCSS generates utilities from the same JSX classes, and Takumi applies them through the css option.",
  },
];

for (const { Card, css, imageName, libraryName, outputName, title, description } of stylesheets) {
  await write(join(outputDir, outputName), css);

  const image = await render(
    <Card description={description} libraryName={libraryName} title={title} />,
    { width, height, css },
  );

  await write(join(outputDir, imageName), image);
}
