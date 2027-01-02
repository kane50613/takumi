# Takumi CSS (354 properties)

Generated from the table that parses your CSS. Use kebab-case or camelCase; run `takumi css <name>` for details.

- Globals: initial inherit unset revert revert-layer revert-rule `--*` var() (prefixes stripped).
- At-rules: @media @container @supports @layer @scope @keyframes @property @font-face @page @theme @apply @starting-style (@supports: decls; @container: size; @page: PDF). No @counter-style; @import: Tailwind v4 (JS/WASM), local/data: (CLI).
- Selectors: basic & :is() :where() :not() :has() :nth-child(An+B of S) :lang() :dir() :scope ::before ::after; attrs (:disabled :enabled :checked :indeterminate :placeholder-shown :read-only :read-write :required :optional). No match: :hover :focus :active :visited ::first-line ::first-letter ::placeholder ::marker ::selection.
- Units: px cm mm q in pt pc em rem ex cap rcap ch lh rlh vw vh vi vb vmin vmax dvh cqw cqh cqi cqb cqmin cqmax % deg rad grad turn s ms dppx x dpi dpcm hz khz (+sv*/lv*/dv*).
- Functions: math (calc round min max clamp mod rem abs sign sin cos tan asin acos atan atan2 pow sqrt hypot log exp), color (rgb rgba hsl hsla hwb lab lch oklab oklch color color-mix light-dark), gradients, attr() (content only); see filter/transform below. No env().
- No: backdrop-blur (backdrop-filter: blur()), text-stroke (-webkit-text-stroke), writing-mode (horizontal-tb), columns/column-count (grid/flex).

## Layout

accent-color
all
appearance
border-collapse
border-spacing
box-sizing: default border-box (not content-box)
caption-side
clear
color-scheme
contain: none content layout style paint (no size/inline-size/strict)
container
container-name
container-type: normal size inline-size
content
counter-increment
counter-reset
counter-set
direction
display: none flex inline-flex grid inline-grid inline block inline-block flow-root contents list-item table inline-table table-header-group table-row-group table-footer-group table-row table-cell table-caption table-column-group table-column
empty-cells
float
list-style
list-style-image
list-style-position
list-style-type: none disc circle square decimal decimal-leading-zero lower-alpha lower-latin upper-alpha upper-latin lower-roman upper-roman disclosure-closed disclosure-open <string>
object-fit
object-position
overflow: auto/scroll clip like hidden
overflow-block
overflow-inline
overflow-x
overflow-y
position: relative absolute static fixed sticky (sticky: in flow, no scroll)
table-layout
unicode-bidi
visibility
z-index

## Sizing

aspect-ratio
block-size
height
inline-size
max-block-size
max-height
max-inline-size
max-width
min-block-size
min-height
min-inline-size
min-width
width

## Spacing

bottom
column-gap
gap: alias grid-gap
inset
inset-block
inset-block-end
inset-block-start
inset-inline
inset-inline-end
inset-inline-start
left
margin
margin-block
margin-block-end
margin-block-start
margin-bottom
margin-inline
margin-inline-end
margin-inline-start
margin-left
margin-right
margin-top
padding
padding-block
padding-block-end
padding-block-start
padding-bottom
padding-inline
padding-inline-end
padding-inline-start
padding-left
padding-right
padding-top
right
row-gap
top

## Border

border
border-block
border-block-color
border-block-end
border-block-end-color
border-block-end-style
border-block-end-width
border-block-start
border-block-start-color
border-block-start-style
border-block-start-width
border-block-style
border-block-width
border-bottom
border-bottom-color
border-bottom-left-radius
border-bottom-right-radius
border-bottom-style
border-bottom-width
border-color
border-end-end-radius
border-end-start-radius
border-inline
border-inline-color
border-inline-end
border-inline-end-color
border-inline-end-style
border-inline-end-width
border-inline-start
border-inline-start-color
border-inline-start-style
border-inline-start-width
border-inline-style
border-inline-width
border-left
border-left-color
border-left-style
border-left-width
border-radius
border-right
border-right-color
border-right-style
border-right-width
border-start-end-radius
border-start-start-radius
border-style
border-top
border-top-color
border-top-left-radius
border-top-right-radius
border-top-style
border-top-width
border-width
corner-bottom-left-shape
corner-bottom-right-shape
corner-shape: 1 to 4 values: notch scoop bevel round squircle square superellipse()
corner-top-left-shape
corner-top-right-shape
outline
outline-color
outline-offset
outline-style
outline-width

## Flexbox

align-content
align-items: normal baseline stretch start end flex-start flex-end self-start self-end center safe unsafe
align-self
box-align
box-orient
box-pack
flex
flex-basis
flex-direction
flex-flow
flex-grow
flex-line-count
flex-shrink
flex-wrap
justify-content: normal stretch space-between space-around space-evenly start end flex-start flex-end flow-start flow-end center left right safe unsafe
justify-items
justify-self
order
place-content
place-items
place-self

## Grid

grid
grid-area
grid-auto-columns
grid-auto-flow
grid-auto-rows
grid-column
grid-column-end
grid-column-start
grid-row
grid-row-end
grid-row-start
grid-template
grid-template-areas
grid-template-columns: tracks repeat() minmax() subgrid
grid-template-rows

## Background

background
background-blend-mode
background-clip
background-color
background-image
background-origin
background-position
background-repeat
background-size
mask
mask-clip
mask-composite
mask-image
mask-origin
mask-position
mask-repeat
mask-size

## Effects

backdrop-filter: same as filter
backface-visibility
box-shadow
clip
clip-path: shapes/path() HTML; url() SVG
clip-rule
filter: none brightness() opacity() contrast() grayscale() hue-rotate() invert() saturate() sepia() blur() drop-shadow() url()
image-rendering
isolation
mix-blend-mode
offset
offset-anchor
offset-distance
offset-path
offset-position
offset-rotate
perspective
perspective-origin
rotate
scale
transform: none translate() translateX() translateY() translate3d() translateZ() scale() scaleX() scaleY() scale3d() scaleZ() skew() skewX() skewY() rotate() rotateX() rotateY() rotateZ() rotate3d() perspective() matrix() matrix3d() (3D perspective in CLI/Node/Rust raster; 2D-equivalent only in WASM, affine fallback in SVG/PDF)
transform-origin
transform-style
translate

## Animation

animation
animation-delay
animation-direction
animation-duration
animation-fill-mode
animation-iteration-count
animation-name
animation-play-state
animation-timing-function
transition
transition-behavior
transition-delay
transition-duration
transition-property
transition-timing-function

## Fragmentation

box-decoration-break
break-after
break-before
break-inside
orphans
page
widows

## Typography

-webkit-line-clamp
-webkit-text-fill-color
-webkit-text-stroke: use for text-stroke (+paint-order: stroke)
-webkit-text-stroke-color
-webkit-text-stroke-width
baseline-source
block-ellipsis
color
continue
font
font-family
font-feature-settings
font-kerning
font-language-override
font-optical-sizing
font-size
font-stretch
font-style
font-synthesis
font-synthesis-small-caps
font-synthesis-style
font-synthesis-weight
font-variant
font-variant-caps
font-variant-east-asian
font-variant-ligatures
font-variant-numeric
font-variant-position
font-variation-settings
font-weight
hyphenate-character
hyphens: soft hyphens (&shy;) only
letter-spacing
line-break
line-clamp
line-height
max-lines
overflow-wrap
tab-size
text-align
text-align-last
text-box
text-box-edge
text-box-trim
text-decoration
text-decoration-color
text-decoration-inset
text-decoration-line
text-decoration-skip-ink
text-decoration-style
text-decoration-thickness
text-fit: none|grow|shrink [consistent|per-line|per-line-all] [%]
text-indent
text-justify
text-overflow
text-shadow
text-transform
text-underline-offset
text-underline-position
text-wrap: wrap nowrap auto balance pretty
text-wrap-mode
text-wrap-style
vertical-align
white-space
white-space-collapse
word-break
word-spacing

## SVG

alignment-baseline
baseline-shift
color-interpolation
color-interpolation-filters
cx
cy
d
dominant-baseline
fill
fill-opacity
fill-rule
flood-color
flood-opacity
lighting-color
marker
marker-end
marker-mid
marker-start
mask-type
opacity
paint-order
r
rx
ry
shape-rendering
stop-color
stop-opacity
stroke
stroke-dasharray
stroke-dashoffset
stroke-linecap
stroke-linejoin
stroke-miterlimit
stroke-opacity
stroke-width
text-anchor
vector-effect
x
y
