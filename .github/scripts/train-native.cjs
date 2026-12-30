const { createHash } = require("node:crypto");
const { cases, weights } = require("./native-scenes.cjs");
const { readFileSync } = require("node:fs");
// node train-native.cjs <binding> [reference]: renders the training scenes, and fails when a reference
// binding draws any of them differently.
const [binding, reference] = process.argv.slice(2);
if (!binding) {
  throw new Error("Pass the native binding path as the first argument.");
}

async function draw(path, pass = 0) {
  const { Renderer } = require(path);
  const renderer = new Renderer();
  const outputs = [];
  for (const [node, options, weight] of Object.values(cases)) {
    if (pass >= weight) {
      continue;
    }
    const bytes = await renderer.render(node, options);
    if (reference) {
      outputs.push(createHash("sha256").update(bytes).digest());
    }
  }
  if (pass >= weights.documents) {
    return outputs;
  }
  await renderer.registerFont(readFileSync("assets/fonts/geist/Geist[wght].woff2"));

  const size = { width: 1200, height: 630 };
  const card = {
    type: "container",
    tw: "flex flex-col gap-6 p-12 bg-blue-900 text-white",
    style: { background: "linear-gradient(135deg, #123, #569)" },
    children: [
      { type: "text", tw: "text-6xl font-bold", text: "Quarterly review" },
      { type: "text", tw: "text-3xl", text: "Revenue and operating expenses" },
      {
        type: "container",
        tw: "grid grid-cols-4 gap-4",
        children: Array.from({ length: 4 }, (_, index) => ({
          type: "container",
          tw: "flex p-4 rounded-xl bg-white text-blue-900 shadow-lg",
          children: [{ type: "text", text: "Quarter " + (index + 1) }],
        })),
      },
    ],
  };
  for (const format of ["png", "webp"]) {
    outputs.push(await renderer.render(card, { ...size, format }));
  }
  outputs.push(await renderer.renderSvg(card, size));
  const title = { type: "text", tw: "text-3xl", text: "Hello" };
  outputs.push(await renderer.renderSvg(title, { width: 600, height: 315 }));
  const grid = `<div style="display:grid;grid-template-columns:repeat(20,1fr);gap:2px;font-size:10px">${"<div>12</div>".repeat(1500)}</div>`;
  outputs.push(await renderer.render(grid, { width: 1200, height: 1600, format: "raw" }));
  outputs.push(await renderer.renderSvg(grid, { width: 1200, height: 1600 }));

  const list = {
    type: "container",
    tw: "flex flex-col gap-4 p-8",
    children: Array.from({ length: 48 }, (_, index) => ({
      type: "container",
      tw: "flex gap-2 rounded-xl bg-blue-100 p-2",
      children: [
        { type: "text", tw: "text-lg font-bold text-blue-900", text: "Order " + index },
        { type: "text", tw: "text-lg", text: "Estimated delivery time and tracking information" },
      ],
    })),
  };
  outputs.push(await renderer.render(list, { width: 1200, height: 1800, format: "raw" }));

  const invoice = readFileSync("takumi-pdf/fixtures/invoice.html", "utf8");
  const text = "Revenue grew across all segments. ".repeat(100);
  outputs.push(
    await renderer.render(`<p>${text}</p>`, {
      width: 1200,
      height: 1600,
      format: "jpeg",
      quality: 75,
    }),
  );
  const table = `<table>${"<tr><td>Revenue</td><td>320</td></tr>".repeat(120)}</table>`;
  const pictures = [
    { type: "png", path: "assets/images/yeecord.png" },
    { type: "png", path: "takumi-pdf/tests/images/checker-indexed.png" },
    { type: "jpeg", path: "takumi-pdf/tests/images/checker.jpg" },
    { type: "jpeg", path: "assets/images/cmyk.jpg" },
    { type: "webp", path: "docs/public/showcase/image-bench.webp" },
    { type: "webp", path: "takumi-pdf/tests/images/gradient-alpha.webp" },
    { type: "webp", path: "takumi-pdf/tests/images/gradient-lossless.webp" },
  ]
    .map(
      ({ type, path }) =>
        `<img src="data:image/${type};base64,${readFileSync(path).toString("base64")}" style="width:300px">`,
    )
    .join("");
  outputs.push(
    await renderer.render(`<div>${pictures}</div>`, { width: 1200, height: 1200, format: "raw" }),
  );
  const article = `<div>${pictures}<p>${text}</p>${table}</div>`;
  for (const page of [invoice, article]) {
    outputs.push(await renderer.render(page, { width: 1200, height: 2400, format: "raw" }));
    outputs.push(
      await renderer.renderPdf(page, {
        size: "A4",
        margin: 40,
        creationDate: "2020-01-01T00:00:00Z",
      }),
    );
  }
  return outputs.map((output) => Buffer.from(output));
}

async function main() {
  const outputs = await draw(binding);
  if (!reference) {
    for (let pass = 1; pass < Math.max(...Object.values(weights)); pass++) {
      await draw(binding, pass);
    }
    return;
  }
  const expected = await draw(reference);
  const different = outputs.flatMap((output, index) =>
    output.equals(expected[index]) ? [] : [index],
  );
  if (different.length > 0) {
    throw new Error(`Scenes ${different.join(", ")} differ from the reference binding.`);
  }
}

main().catch((error) => {
  console.error(error);
  process.exitCode = 1;
});
