import type { TakumiWarning } from "../types";
import { emit } from "../warning";
import { camelToKebab } from "./utils";

/** Props React DOM writes no attribute for, or which the element builder reads itself. */
const nonAttributeProps = new Set([
  "children",
  "style",
  "ref",
  "key",
  "dangerouslySetInnerHTML",
  "suppressHydrationWarning",
  "suppressContentEditableWarning",
]);

/** The props React DOM writes `true` and `false` for, as it does any `aria-*` or `data-*` prop. */
const booleanishProps = new Set(["contentEditable", "draggable", "spellCheck"]);

/** The attribute names React DOM writes for props that spell them otherwise. */
const attributeNames: Record<string, string> = {
  acceptCharset: "accept-charset",
  className: "class",
  htmlFor: "for",
  httpEquiv: "http-equiv",
};

// React DOM's `possibleStandardNames` for SVG presentation attributes, which it writes in kebab case.
const kebabCaseProps = new Set(
  "accentHeight alignmentBaseline arabicForm baselineShift capHeight clipPath clipRule colorInterpolation colorInterpolationFilters colorProfile colorRendering dominantBaseline enableBackground fillOpacity fillRule floodColor floodOpacity fontFamily fontSize fontSizeAdjust fontStretch fontStyle fontVariant fontWeight glyphName glyphOrientationHorizontal glyphOrientationVertical horizAdvX horizOriginX imageRendering letterSpacing lightingColor markerEnd markerMid markerStart overlinePosition overlineThickness paintOrder pointerEvents renderingIntent shapeRendering stopColor stopOpacity strikethroughPosition strikethroughThickness strokeDasharray strokeDashoffset strokeLinecap strokeLinejoin strokeMiterlimit strokeOpacity strokeWidth textAnchor textDecoration textRendering transformOrigin underlinePosition underlineThickness unicodeBidi unicodeRange unitsPerEm vAlphabetic vHanging vIdeographic vMathematical vectorEffect vertAdvY vertOriginX vertOriginY wordSpacing writingMode xHeight".split(
    " ",
  ),
);

// React DOM's `unitlessNumbers`, the style properties whose numbers it writes without `px`.
const unitlessNumbers = new Set(
  "animationIterationCount aspectRatio borderImageOutset borderImageSlice borderImageWidth boxFlex boxFlexGroup boxOrdinalGroup columnCount columns flex flexGrow flexPositive flexShrink flexNegative flexOrder gridArea gridRow gridRowEnd gridRowSpan gridRowStart gridColumn gridColumnEnd gridColumnSpan gridColumnStart fontWeight lineClamp lineHeight opacity order orphans scale tabSize widows zIndex zoom fillOpacity floodOpacity stopOpacity strokeDasharray strokeDashoffset strokeMiterlimit strokeOpacity strokeWidth MozAnimationIterationCount MozBoxFlex MozBoxFlexGroup MozLineClamp msAnimationIterationCount msFlex msZoom msFlexGrow msFlexNegative msFlexOrder msFlexPositive msFlexShrink msGridColumn msGridColumnSpan msGridRow msGridRowSpan WebkitAnimationIterationCount WebkitBoxFlex WebKitBoxFlexGroup WebkitBoxOrdinalGroup WebkitColumnCount WebkitColumns WebkitFlex WebkitFlexGrow WebkitFlexPositive WebkitFlexShrink WebkitLineClamp".split(
    " ",
  ),
);

const cssPropertyName = /^(?:--|-?[A-Za-z_\u0080-\u{10FFFF}])[\w\u0080-\u{10FFFF}-]*$/u;
const cssClosingBrackets = new Map([
  ["(", ")"],
  ["[", "]"],
  ["{", "}"],
]);

/**
 * What an element's props give its element: the attributes and the `style` text. An attribute
 * value is `unknown` past the types React DOM writes, since only the renderer can tell image data.
 */
export interface ElementAttributes {
  attributes: Record<string, unknown>;
  style: string | undefined;
}

/**
 * The attributes React DOM writes for the props of a `tag` element, with the prop named
 * `tailwindProp` as `tw`, and the `style` text its `style` prop sets.
 */
export function elementAttributes(
  tag: string,
  props: Record<string, unknown>,
  tailwindProp: string,
  report: (warnings: TakumiWarning[]) => void = emit,
): ElementAttributes {
  const attributes: Record<string, unknown> = {};

  for (const [name, value] of Object.entries(props)) {
    // `className` wins over `class`, as React DOM writes it first and an HTML parser keeps the first.
    if (nonAttributeProps.has(name) || (name === "class" && props.className != null)) {
      continue;
    }

    const attribute =
      tag.toLowerCase() === "img" && name === "src"
        ? sourceValue(value)
        : attributeValue(name, value);

    if (attribute !== undefined) {
      attributes[name === tailwindProp ? "tw" : attributeName(name)] = attribute;
    }
  }

  const style = props.style;

  return { attributes, style: typeof style === "string" ? style : declarationsText(style, report) };
}

/** The attribute name React DOM writes for the prop `name`. */
function attributeName(name: string): string {
  return attributeNames[name] ?? (kebabCaseProps.has(name) ? camelToKebab(name) : name);
}

/**
 * The value React DOM writes for the prop `name`, `undefined` when it writes none, as for a
 * function. Image data passes through, since only the renderer reads it.
 */
function attributeValue(name: string, value: unknown): unknown {
  if (typeof value === "boolean") {
    if (booleanishProps.has(name) || name.startsWith("aria-") || name.startsWith("data-")) {
      return String(value);
    }

    return value;
  }

  if (typeof value === "string" || typeof value === "number") {
    return value;
  }

  if (typeof value === "bigint") {
    return String(value);
  }

  // React DOM writes any other object as the string it converts to, such as `a,b` for a list.
  if (typeof value === "object" && value !== null) {
    return String(value);
  }

  return undefined;
}

/**
 * The `src` of an `<img>`: text as {@link attributeValue} writes it, or image data, which passes
 * through for the renderer to read and check as bytes or raw RGBA pixels.
 */
function sourceValue(value: unknown): unknown {
  if (typeof value === "object" && value !== null && !Array.isArray(value)) {
    return value;
  }

  return attributeValue("src", value);
}

/**
 * The `style` text a style object sets, as React DOM's `pushStyleAttribute` writes it, `undefined`
 * when it sets nothing.
 * <https://github.com/facebook/react/blob/main/packages/react-dom-bindings/src/server/ReactFizzConfigDOM.js>
 */
export function declarationsText(
  style: unknown,
  report: (warnings: TakumiWarning[]) => void = emit,
): string | undefined {
  if (typeof style !== "object" || style === null) {
    return undefined;
  }

  const declarations: string[] = [];

  for (const [key, value] of Object.entries(style)) {
    if (value == null || typeof value === "boolean" || value === "") {
      continue;
    }

    const property = key.startsWith("--") ? key : camelToKebab(key);
    const text =
      typeof value === "number" && value !== 0 && !key.startsWith("--") && !unitlessNumbers.has(key)
        ? `${value}px`
        : String(value).trim();

    // A declaration that would not stay one in the `style` text is dropped, as the renderer drops
    // an invalid one, so it cannot add declarations of its own.
    if (!cssPropertyName.test(property) || !isCssDeclarationValue(text)) {
      report([
        {
          code: "invalid-css",
          message: `invalid value \`${property}: ${text}\` in a style object`,
        },
      ]);
      continue;
    }

    declarations.push(`${property}:${text}`);
  }

  return declarations.length > 0 ? declarations.join(";") : undefined;
}

/**
 * The characters {@link isCssDeclarationValue} acts on. The scan jumps between them, since a
 * value can hold a data URL hundreds of kilobytes long.
 */
const cssSignificant = /[\\"'\n\r\f;()[\]{}]|\/\*/g;

/** Whether `value` stays inside one CSS declaration; trailing semicolons are allowed. */
function isCssDeclarationValue(value: string): boolean {
  const expectedClosers: string[] = [];
  let quote: string | undefined;

  cssSignificant.lastIndex = 0;

  for (let match = cssSignificant.exec(value); match; match = cssSignificant.exec(value)) {
    const { index } = match;
    const [char] = match;

    if (char === "\\") {
      if (index === value.length - 1) {
        return false;
      }

      // An escaped CRLF is one newline, which continues the string.
      cssSignificant.lastIndex = index + (value.startsWith("\r\n", index + 1) ? 3 : 2);
      continue;
    }

    if (quote) {
      // CSS ends a string at a raw line break, so what follows would read as declarations.
      if (char === "\n" || char === "\r" || char === "\f") {
        return false;
      }

      if (char === quote) {
        quote = undefined;
      }
      continue;
    }

    if (char === '"' || char === "'") {
      quote = char;
      continue;
    }

    if (char === "/*") {
      const commentEnd = value.indexOf("*/", index + 2);

      if (commentEnd === -1) {
        return false;
      }

      cssSignificant.lastIndex = commentEnd + 2;
      continue;
    }

    const closer = cssClosingBrackets.get(char);

    if (closer) {
      expectedClosers.push(closer);
      continue;
    }

    if (char === ")" || char === "]" || char === "}") {
      if (expectedClosers.pop() !== char) {
        return false;
      }
      continue;
    }

    if (char === ";" && expectedClosers.length === 0) {
      return /^[;\s]*$/.test(value.slice(index));
    }
  }

  return quote === undefined && expectedClosers.length === 0;
}
