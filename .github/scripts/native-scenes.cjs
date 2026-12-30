const box = (style, children = []) => ({
  type: "container",
  style: { width: "100%", height: "100%", ...style },
  children,
});
const text = (s, style = {}) => ({
  type: "text",
  text: s,
  style: { fontSize: 48, ...style },
});
const cases = {};
const add = (k, node, format = "raw") => {
  cases[`${k} ${format}`] = [node, { width: 1200, height: 630, format }];
};
const C = "#dbf4ff, #fff1f1",
  T = "rgba(0,124,240,.6), rgba(255,0,128,.2)",
  M = "red, yellow 20%, lime 45%, blue 70%, red";
const repeating = {
  two: "#dbf4ff, #a0c0ff 40px",
  alpha: "rgba(0,124,240,.6), rgba(255,0,128,.2) 40px",
  many: "red, yellow 8px, lime 18px, blue 28px, red 40px",
  hard: "#dbf4ff 0 20px, #a0c0ff 20px 40px",
};
for (const [n, c] of Object.entries({
  two: C,
  alpha: T,
  many: M,
  hard: "red 50%, blue 50%",
  oklch: null,
})) {
  for (const d of [
    "to bottom",
    "to top",
    "to right",
    "to left",
    "to bottom right",
    "30deg",
    "135deg",
    "200deg",
  ]) {
    add(
      `linear ${d} ${n}`,
      box({
        backgroundImage: `linear-gradient(${d}${c ? "" : " in oklch"}, ${c ?? C})`,
      }),
    );
  }
  for (const f of [
    "radial-gradient(circle",
    "radial-gradient(ellipse at top left",
    "radial-gradient(closest-side",
    "conic-gradient(from 0deg",
    "conic-gradient(from 45deg at 30% 70%",
    "repeating-linear-gradient(to bottom",
    "repeating-linear-gradient(45deg",
    "repeating-radial-gradient(circle",
  ]) {
    if (c) {
      add(
        `${f} ${n}`,
        box({
          backgroundImage: `${f}, ${f.startsWith("repeating") ? repeating[n] : c})`,
        }),
      );
    }
  }
}
for (const s of ["40px 40px", "33.3% 25%", "1px 100%", "100% 1px"]) {
  for (const d of ["to bottom", "to right"]) {
    add(
      `tiled ${s} ${d}`,
      box({
        backgroundImage: `linear-gradient(${d}, ${C})`,
        backgroundSize: s,
      }),
    );
  }
}
const G = { backgroundImage: `linear-gradient(to bottom, ${C})` },
  inner = (s) => box({ padding: 60, backgroundColor: "#fff" }, [box(s)]);
for (const [k, s] of Object.entries({
  solid: { backgroundColor: "#246" },
  translucent: { backgroundColor: "#2468" },
  radius: { ...G, borderRadius: 40 },
  "radius one corner": { ...G, borderTopLeftRadius: 200 },
  "radius ellipse": { ...G, borderRadius: "50%" },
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
  opacity: { ...G, opacity: 0.5 },
  rotate: { ...G, transform: "rotate(10deg)" },
  "rotate 90": { ...G, transform: "rotate(90deg)" },
  scale: { ...G, transform: "scale(.7)" },
  skew: { ...G, transform: "skewX(12deg)" },
  flip: { ...G, transform: "scaleX(-1)" },
  "clip circle": { ...G, clipPath: "circle(40%)" },
  "clip polygon": { ...G, clipPath: "polygon(50% 0, 100% 100%, 0 80%)" },
  "clip inset": { ...G, clipPath: "inset(10% 20%)" },
  "mask down": {
    ...G,
    maskImage: "linear-gradient(to bottom, black, transparent)",
  },
  "mask right": {
    ...G,
    maskImage: "linear-gradient(to right, black, transparent)",
  },
  "mask radial": {
    ...G,
    maskImage: "radial-gradient(circle, black, transparent)",
  },
})) {
  add(`box ${k}`, inner(s));
}
for (const f of [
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
  add(`filter ${f}`, inner({ ...G, filter: f }));
  add(
    `backdrop ${f}`,
    box({ backgroundImage: `linear-gradient(45deg, ${M})`, padding: 80 }, [
      box({ backdropFilter: f, backgroundColor: "#fff3" }),
    ]),
  );
}
for (const m of [
  "multiply",
  "screen",
  "overlay",
  "darken",
  "lighten",
  "color-dodge",
  "color-burn",
  "hard-light",
  "soft-light",
  "difference",
  "exclusion",
  "hue",
  "saturation",
  "color",
  "luminosity",
  "plus-lighter",
]) {
  add(
    `blend ${m}`,
    box({ backgroundImage: `linear-gradient(45deg, ${M})` }, [
      box({ backgroundColor: "#48c8", mixBlendMode: m }),
    ]),
  );
}
const L = "Sphinx of black quartz, judge my vow. ".repeat(24);
for (const [k, s] of Object.entries({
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
    ...G,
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
  add(`text ${k}`, box({ backgroundColor: "#fff" }, [text(L, s)]));
}
for (const [n, s] of Object.entries({
  grid: { display: "grid", gridTemplateColumns: "repeat(12, 1fr)", gap: 4 },
  flex: { display: "flex", flexWrap: "wrap", gap: 4 },
  block: { display: "block" },
})) {
  add(
    `layout ${n}`,
    box(
      s,
      Array.from({ length: 240 }, (_, i) => ({
        type: "container",
        style: {
          width: 80,
          height: 24,
          backgroundColor: `hsl(${i * 7}, 60%, 60%)`,
        },
        children: [text(String(i), { fontSize: 12 })],
      })),
    ),
  );
}
// what each encoder sees: flat, smooth in each direction, text, noise-like
const E = {
  flat: box({ backgroundColor: "#246" }),
  down: box(G),
  right: box({ backgroundImage: `linear-gradient(to right, ${C})` }),
  diagonal: box({ backgroundImage: `linear-gradient(135deg, ${M})` }),
  radial: box({ backgroundImage: `radial-gradient(circle, ${M})` }),
  text: box({ backgroundColor: "#fff" }, [text(L)]),
  "text on gradient": box({ backgroundImage: "linear-gradient(to bottom right, #f48120, #000)" }, [
    text(L, { color: "#fff" }),
  ]),
  alpha: box({}, [
    box({
      backgroundImage: `linear-gradient(to bottom, ${T})`,
      borderRadius: 80,
    }),
  ]),
};
for (const [k, n] of Object.entries(E)) {
  for (const f of ["png", "webp", "jpeg"]) {
    add(`encode ${k}`, n, f);
  }
}
module.exports = cases;
