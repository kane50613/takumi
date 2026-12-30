const box = (style, children = []) => ({
  type: "container",
  style: { width: "100%", height: "100%", ...style },
  children,
});
const text = (content, style = {}) => ({
  type: "text",
  text: content,
  style: { fontSize: 48, ...style },
});
// A document draws many lines of text but rarely uses every gradient direction.
const weights = { graphics: 1, text: 3, layout: 3, documents: 12 };
const cases = {};
const add = (name, node, format = "raw", weight = weights.graphics) => {
  cases[`${name} ${format}`] = [node, { width: 1200, height: 630, format }, weight];
};
const twoStops = "#dbf4ff, #fff1f1";
const translucent = "rgba(0,124,240,.6), rgba(255,0,128,.2)";
const manyStops = "red, yellow 20%, lime 45%, blue 70%, red";
const directions = [
  "to bottom",
  "to top",
  "to right",
  "to left",
  "to bottom right",
  "30deg",
  "135deg",
  "200deg",
];
const shapes = [
  "radial-gradient(circle",
  "radial-gradient(ellipse at top left",
  "radial-gradient(closest-side",
  "conic-gradient(from 0deg",
  "conic-gradient(from 45deg at 30% 70%",
];
const repeatingShapes = [
  "repeating-linear-gradient(to bottom",
  "repeating-linear-gradient(45deg",
  "repeating-radial-gradient(circle",
];
const palettes = [
  ["two", twoStops, "#dbf4ff, #a0c0ff 40px"],
  ["alpha", translucent, "rgba(0,124,240,.6), rgba(255,0,128,.2) 40px"],
  ["many", manyStops, "red, yellow 8px, lime 18px, blue 28px, red 40px"],
  ["hard", "red 50%, blue 50%", "#dbf4ff 0 20px, #a0c0ff 20px 40px"],
  ["oklch", twoStops],
];
for (const [name, stops, repeatedStops] of palettes) {
  const space = name === "oklch" ? " in oklch" : "";
  for (const direction of directions) {
    add(
      `linear ${direction} ${name}`,
      box({ backgroundImage: `linear-gradient(${direction}${space}, ${stops})` }),
    );
  }
  if (repeatedStops) {
    for (const [variants, colors] of [
      [shapes, stops],
      [repeatingShapes, repeatedStops],
    ]) {
      for (const shape of variants) {
        add(`${shape} ${name}`, box({ backgroundImage: `${shape}, ${colors})` }));
      }
    }
  }
}
for (const size of ["40px 40px", "33.3% 25%", "1px 100%", "100% 1px"]) {
  for (const direction of ["to bottom", "to right"]) {
    add(
      `tiled ${size} ${direction}`,
      box({
        backgroundImage: `linear-gradient(${direction}, ${twoStops})`,
        backgroundSize: size,
      }),
    );
  }
}
const vertical = { backgroundImage: `linear-gradient(to bottom, ${twoStops})` },
  inner = (style) => box({ padding: 60, backgroundColor: "#fff" }, [box(style)]);
for (const [name, style] of Object.entries({
  solid: { backgroundColor: "#246" },
  translucent: { backgroundColor: "#2468" },
  radius: { ...vertical, borderRadius: 40 },
  "radius one corner": { ...vertical, borderTopLeftRadius: 200 },
  "radius ellipse": { ...vertical, borderRadius: "50%" },
  border: { border: "8px solid #345" },
  "border dashed": { border: "8px dashed #345" },
  "border dotted": { border: "8px dotted #345" },
  "border double": { border: "9px double #345" },
  "border sides": {
    borderWidth: "2px 8px 14px 20px",
    borderStyle: "solid",
    borderColor: "red lime blue gold",
  },
  "border radius": { border: "8px solid #345", borderRadius: 40 },
  outline: { outline: "6px solid #345" },
  shadow: { backgroundColor: "#fff", boxShadow: "0 10px 40px rgba(0,0,0,.4)" },
  "shadow hard": { backgroundColor: "#fff", boxShadow: "10px 10px 0 #333" },
  "shadow inset": { boxShadow: "inset 0 0 40px rgba(0,0,0,.4)" },
  "shadow radius": {
    backgroundColor: "#fff",
    borderRadius: 40,
    boxShadow: "0 0 80px 10px rgba(0,0,0,.4)",
  },
  opacity: { ...vertical, opacity: 0.5 },
  rotate: { ...vertical, transform: "rotate(10deg)" },
  "rotate 90": { ...vertical, transform: "rotate(90deg)" },
  scale: { ...vertical, transform: "scale(.7)" },
  skew: { ...vertical, transform: "skewX(12deg)" },
  flip: { ...vertical, transform: "scaleX(-1)" },
  "clip circle": { ...vertical, clipPath: "circle(40%)" },
  "clip polygon": { ...vertical, clipPath: "polygon(50% 0, 100% 100%, 0 80%)" },
  "clip inset": { ...vertical, clipPath: "inset(10% 20%)" },
  "mask down": {
    ...vertical,
    maskImage: "linear-gradient(to bottom, black, transparent)",
  },
  "mask right": {
    ...vertical,
    maskImage: "linear-gradient(to right, black, transparent)",
  },
  "mask radial": {
    ...vertical,
    maskImage: "radial-gradient(circle, black, transparent)",
  },
})) {
  add(`box ${name}`, inner(style));
}
for (const filter of [
  "blur(2px)",
  "blur(20px)",
  "grayscale(1)",
  "brightness(1.3)",
  "contrast(1.4)",
  "saturate(2)",
  "sepia(1)",
  "invert(1)",
  "hue-rotate(90deg)",
  "opacity(.5)",
  "drop-shadow(0 8px 12px #0008)",
]) {
  add(`filter ${filter}`, inner({ ...vertical, filter }));
  add(
    `backdrop ${filter}`,
    box({ backgroundImage: `linear-gradient(45deg, ${manyStops})`, padding: 80 }, [
      box({ backdropFilter: filter, backgroundColor: "#fff3" }),
    ]),
  );
}
const blendModes =
  "multiply screen overlay darken lighten color-dodge color-burn hard-light soft-light difference exclusion hue saturation color luminosity plus-lighter";
for (const mode of blendModes.split(" ")) {
  add(
    `blend ${mode}`,
    box({ backgroundImage: `linear-gradient(45deg, ${manyStops})` }, [
      box({ backgroundColor: "#48c8", mixBlendMode: mode }),
    ]),
  );
}
const paragraph = "Sphinx of black quartz, judge my vow. ".repeat(24);
for (const [name, style] of Object.entries({
  plain: {},
  small: { fontSize: 14 },
  large: { fontSize: 160 },
  bold: { fontWeight: 700 },
  shadow: { textShadow: "2px 4px 6px #0008" },
  stroke: { WebkitTextStroke: "2px red" },
  underline: { textDecoration: "underline" },
  wavy: { textDecoration: "underline wavy red" },
  spacing: { letterSpacing: 3 },
  justify: { textAlign: "justify" },
  ellipsis: { lineClamp: 3, textOverflow: "ellipsis" },
  balance: { textWrap: "balance" },
  "clip down": {
    ...vertical,
    backgroundImage: "linear-gradient(to bottom, red, blue)",
    backgroundClip: "text",
    color: "transparent",
  },
  "clip right": {
    backgroundImage: "linear-gradient(to right, red, blue)",
    backgroundClip: "text",
    color: "transparent",
  },
  rotated: { transform: "rotate(8deg)" },
})) {
  add(
    `text ${name}`,
    box({ backgroundColor: "#fff" }, [text(paragraph, style)]),
    "raw",
    weights.text,
  );
}
for (const [name, style] of Object.entries({
  grid: { display: "grid", gridTemplateColumns: "repeat(12, 1fr)", gap: 4 },
  flex: { display: "flex", flexWrap: "wrap", gap: 4 },
  block: { display: "block" },
})) {
  add(
    `layout ${name}`,
    box(
      style,
      Array.from({ length: 240 }, (_, index) => ({
        type: "container",
        style: {
          width: 80,
          height: 24,
          backgroundColor: `hsl(${index * 7}, 60%, 60%)`,
        },
        children: [text(String(index), { fontSize: 12 })],
      })),
    ),
    "raw",
    weights.layout,
  );
}
// what each encoder sees: flat, smooth in each direction, text, noise-like
const encoderScenes = {
  flat: box({ backgroundColor: "#246" }),
  down: box(vertical),
  right: box({ backgroundImage: `linear-gradient(to right, ${twoStops})` }),
  diagonal: box({ backgroundImage: `linear-gradient(135deg, ${manyStops})` }),
  radial: box({ backgroundImage: `radial-gradient(circle, ${manyStops})` }),
  text: box({ backgroundColor: "#fff" }, [text(paragraph)]),
  "text on gradient": box({ backgroundImage: "linear-gradient(to bottom right, #f48120, #000)" }, [
    text(paragraph, { color: "#fff" }),
  ]),
  alpha: box({}, [
    box({
      backgroundImage: `linear-gradient(to bottom, ${translucent})`,
      borderRadius: 80,
    }),
  ]),
};
for (const [name, node] of Object.entries(encoderScenes)) {
  for (const format of ["png", "webp", "jpeg"]) {
    add(`encode ${name}`, node, format);
  }
}
module.exports = { cases, weights };
