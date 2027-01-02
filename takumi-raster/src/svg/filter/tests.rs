use crate::{pixel_budget::PixelBudget, pixmap::Pixmap, svg::drawing::LayerRoom};
use takumi_core::{
  geometry::Size,
  resources::image::{ImageError, parse_svg_filter},
  style::Affine,
};

use super::{apply, apply::apply_to_layer};

/// Applies the SVG `<filter>` with `id="{filter_id}"` in `markup` to a premultiplied RGBA `layer`
/// in place. An invalid filter reference hides the element.
fn apply_svg_filter(
  layer: &mut [u8],
  width: u32,
  height: u32,
  markup: &str,
  filter_id: &str,
) -> Result<(), ImageError> {
  let Some(filter) = parse_svg_filter(markup, filter_id, width, height)? else {
    layer.fill(0);
    return Ok(());
  };

  apply_to_layer(
    &filter,
    layer,
    width,
    height,
    (0, 0),
    &PixelBudget::default(),
  )
}

fn filtered_layer(filter: &str, size: u32) -> Vec<u8> {
  let mut layer = vec![255u8; (size * size * 4) as usize];

  apply_svg_filter(&mut layer, size, size, filter, "f").expect("the filter runs");
  layer
}

/// Whether `primitives` run over a layer of 4 by 4 with `pixels` left.
fn runs_within(primitives: &str, pixels: u64) -> bool {
  let markup =
    format!(r#"<filter id="f" x="0" y="0" width="100%" height="100%">{primitives}</filter>"#);
  let filter = parse_svg_filter(&markup, "f", 4, 4).unwrap().unwrap();

  apply_to_layer(
    &filter,
    &mut [255; 64],
    4,
    4,
    (0, 0),
    &PixelBudget::new(pixels),
  )
  .is_ok()
}

#[test]
fn a_primitive_spends_its_inputs_cells_and_octaves() {
  let merge = format!("<feMerge>{}</feMerge>", "<feMergeNode/>".repeat(5));
  let convolve = format!(
    r#"<feConvolveMatrix order="5" kernelMatrix="{}"/>"#,
    "1 ".repeat(25)
  );

  for (primitive, passes) in [
    ("<feOffset/>", 1),
    (merge.as_str(), 5),
    (convolve.as_str(), 25),
    (
      r#"<feTurbulence baseFrequency=".1" numOctaves="9"/>"#,
      9 * 4 * 4,
    ),
    (r#"<feTurbulence numOctaves="0"/>"#, 1),
    (r#"<feGaussianBlur stdDeviation="2"/>"#, 1),
    (r#"<feGaussianBlur stdDeviation="2 3"/>"#, 3),
  ] {
    let pixels = 16 * (1 + passes);

    assert!(runs_within(primitive, pixels), "{primitive}");
    assert!(!runs_within(primitive, pixels - 1), "{primitive}");
  }

  // The coarsest reduction writes 3×3. Doubling back up reads a 5×5 margin.
  let shadow = r#"<feDropShadow stdDeviation="8"/>"#;
  let pixels = 16 + 16 + 9 + 25 + 16 + 16;
  assert!(runs_within(shadow, pixels));
  assert!(!runs_within(shadow, pixels - 1));
}

#[test]
fn lighting_a_layer_larger_than_the_filter_region_stays_in_bounds() {
  for light in [
    r#"<feDiffuseLighting in="SourceGraphic"><feDistantLight azimuth="45" elevation="45"/></feDiffuseLighting>"#,
    r#"<feSpecularLighting in="SourceAlpha" specularExponent="2"><fePointLight x="3" y="3" z="4"/></feSpecularLighting>"#,
  ] {
    let filter = parse_svg_filter(
      &format!(
        r#"<filter id="f" filterUnits="userSpaceOnUse" x="2" y="2" width="5" height="5">{light}</filter>"#
      ),
      "f",
      12,
      12,
    )
    .expect("the markup parses")
    .expect("a filter");
    let mut layer = Pixmap::new(Size::new(12, 12)).expect("a pixmap");

    layer.pixels_mut().fill([0, 0, 0, 255]);
    apply(
      &filter,
      Affine::IDENTITY,
      &mut layer,
      LayerRoom::new(
        &PixelBudget::default(),
        &takumi_core::resources::cache::Cache::for_svg(),
      ),
    );
  }
}

#[test]
fn a_filter_region_of_a_million_units_allocates_only_the_layer() {
  filtered_layer(
    r#"<filter id="f" filterUnits="userSpaceOnUse" x="-1000000" y="-1000000" width="2000000" height="2000000"><feGaussianBlur stdDeviation="2"/></filter>"#,
    8,
  );
}

#[test]
fn a_filter_keeping_thousands_of_results_alive_ends() {
  let flood = (0..2000).fold(String::new(), |mut markup, index| {
    markup.push_str(&format!(r#"<feFlood result="r{index}"/>"#));
    markup
  });
  let nodes = (0..2000).fold(String::new(), |mut markup, index| {
    markup.push_str(&format!(r#"<feMergeNode in="r{index}"/>"#));
    markup
  });

  filtered_layer(
    &format!(r#"<filter id="f">{flood}<feMerge>{nodes}</feMerge></filter>"#),
    1024,
  );
}

#[test]
fn a_convolution_of_a_million_cells_passes_the_source_graphic_through() {
  let kernel = "0 ".repeat(1_000_000);
  let layer = filtered_layer(
    &format!(r#"<filter id="f"><feConvolveMatrix order="1000" kernelMatrix="{kernel}"/></filter>"#),
    64,
  );

  assert!(layer.iter().all(|&channel| channel == 255));
}

#[test]
fn a_morphology_radius_past_the_layer_costs_the_layer_once() {
  filtered_layer(
    r#"<filter id="f"><feMorphology radius="100000" operator="dilate"/></filter>"#,
    2000,
  );
}

#[test]
fn a_billion_octaves_of_noise_end() {
  filtered_layer(
    r#"<filter id="f"><feTurbulence baseFrequency="0.05" numOctaves="1000000000"/></filter>"#,
    16,
  );
}

fn pixel(layer: &[u8], size: u32, x: u32, y: u32) -> [u8; 4] {
  let start = ((y * size + x) * 4) as usize;

  [
    layer[start],
    layer[start + 1],
    layer[start + 2],
    layer[start + 3],
  ]
}

#[test]
fn filter_markup_may_use_xlink_without_declaring_it() {
  let mut layer = vec![255u8; 16 * 16 * 4];

  assert!(
    apply_svg_filter(
      &mut layer,
      16,
      16,
      r##"<filter id="f"><feImage xlink:href="#missing"/></filter>"##,
      "f"
    )
    .is_ok()
  );
}

#[test]
fn a_tiled_linear_rgb_result_converts_back_to_srgb() {
  let layer = filtered_layer(
    r#"<filter id="f"><feFlood flood-color="rgb(200, 100, 50)"/><feGaussianBlur stdDeviation="1" result="a"/><feTile in="a"/></filter>"#,
    20,
  );
  let [red, green, blue, alpha] = pixel(&layer, 20, 10, 10);

  assert!(
    red.abs_diff(200) <= 2 && green.abs_diff(100) <= 2 && blue.abs_diff(50) <= 2 && alpha == 255,
    "{:?}",
    [red, green, blue, alpha]
  );
}

#[test]
fn a_tile_cut_by_the_filter_region_repeats_its_whole_subregion() {
  let layer = filtered_layer(
    r#"<filter id="f" filterUnits="userSpaceOnUse" x="0" y="0" width="8" height="8"><feFlood flood-color="lime" x="-1" y="0" width="3" height="8" result="a"/><feTile in="a"/></filter>"#,
    8,
  );
  let row: Vec<u8> = (0..8).map(|x| pixel(&layer, 8, x, 4)[3]).collect();

  assert_eq!(row, [255, 255, 0, 255, 255, 0, 255, 255]);
}

#[test]
fn a_tile_past_the_layer_but_inside_the_filter_region_repeats_its_pixels() {
  let layer = filtered_layer(
    r#"<filter id="f" filterUnits="userSpaceOnUse" x="-1" y="0" width="9" height="8"><feFlood flood-color="lime" x="-1" y="0" width="3" height="8" result="a"/><feTile in="a"/></filter>"#,
    8,
  );
  let row: Vec<u8> = (0..8).map(|x| pixel(&layer, 8, x, 4)[3]).collect();

  assert_eq!(row, [255; 8]);
}

#[test]
fn a_tile_at_the_edge_of_i32_does_not_overflow() {
  filtered_layer(
    r#"<filter id="f"><feFlood flood-color="lime" x="-2147483648" width="256" result="a"/><feTile in="a"/></filter>"#,
    8,
  );
}

#[test]
fn a_tile_of_nothing_is_transparent_and_the_filter_goes_on() {
  let layer = filtered_layer(
    r#"<filter id="f" filterUnits="userSpaceOnUse" x="0" y="0" width="8" height="8"><feFlood flood-color="lime" x="-20" y="0" width="3" height="8" result="a"/><feTile in="a" result="t"/><feFlood flood-color="blue" result="b"/><feMerge><feMergeNode in="b"/><feMergeNode in="t"/></feMerge></filter>"#,
    8,
  );

  assert_eq!(pixel(&layer, 8, 4, 4), [0, 0, 255, 255]);
}

#[test]
fn a_lighting_color_lights_in_its_own_color() {
  let layer = filtered_layer(
    r#"<filter id="f"><feDiffuseLighting lighting-color="rgb(200, 100, 50)"><feDistantLight elevation="90"/></feDiffuseLighting></filter>"#,
    16,
  );
  let [red, green, blue, _] = pixel(&layer, 16, 8, 8);

  assert!(
    red.abs_diff(200) <= 2 && green.abs_diff(100) <= 2 && blue.abs_diff(50) <= 2,
    "{:?}",
    [red, green, blue]
  );
}

#[test]
fn a_specular_exponent_past_128_clamps_instead_of_clearing() {
  let layer = filtered_layer(
    r#"<filter id="f"><feSpecularLighting specularExponent="200"><feDistantLight elevation="90"/></feSpecularLighting></filter>"#,
    16,
  );

  assert_ne!(pixel(&layer, 16, 8, 8), [0, 0, 0, 0]);
}

#[test]
fn a_background_image_input_reads_the_result_before() {
  let layer = filtered_layer(
    r#"<filter id="f"><feFlood flood-color="rgb(0, 0, 255)"/><feComposite in="BackgroundImage" in2="BackgroundImage"/></filter>"#,
    16,
  );
  let [red, _, blue, _] = pixel(&layer, 16, 8, 8);

  assert!(blue > 200 && red < 50, "{:?}", pixel(&layer, 16, 8, 8));
}

#[test]
fn a_bounding_box_subregion_is_a_fraction_of_the_box() {
  let layer = filtered_layer(
    r#"<filter id="f" primitiveUnits="objectBoundingBox"><feColorMatrix type="saturate" values="1" x="0.25" width="0.5"/></filter>"#,
    40,
  );

  assert_eq!(pixel(&layer, 40, 20, 20), [255, 255, 255, 255]);
  assert_eq!(pixel(&layer, 40, 4, 20), [0, 0, 0, 0]);
}

#[test]
fn tiling_repeats_the_input_across_the_region() {
  let layer = filtered_layer(
    r#"<filter id="f" filterUnits="userSpaceOnUse" x="0" y="0" width="8" height="8"><feFlood x="2" y="2" width="2" height="2" flood-color="green" result="a"/><feTile in="a"/></filter>"#,
    8,
  );

  for (x, y) in [(0, 0), (3, 3), (7, 7)] {
    let index = (y * 8 + x) * 4;

    assert_eq!(layer[index..index + 4], [0, 128, 0, 255], "({x}, {y})");
  }
}

#[test]
fn a_drop_shadow_uses_only_the_blurred_alpha() {
  let mut pixels = vec![0; 64 * 32 * 4];
  for y in 8..24 {
    for x in 4..16 {
      let start = (y * 64 + x) * 4;
      pixels[start..start + 4].copy_from_slice(&[52, 91, 123, 143]);
    }
  }
  let render = |primitive: &str| {
    let mut layer = pixels.clone();
    let markup =
      format!(r#"<filter id="f" x="0" y="0" width="100%" height="100%">{primitive}</filter>"#);
    apply_svg_filter(&mut layer, 64, 32, &markup, "f").unwrap();
    layer
  };
  let blurred = render(r#"<feGaussianBlur stdDeviation="2 4"/>"#);
  let shadow = render(r#"<feDropShadow dx="32" dy="0" stdDeviation="2 4" flood-color="black"/>"#);
  assert!(
    shadow
      .as_chunks::<256>()
      .0
      .iter()
      .any(|row| row[128..].iter().any(|&v| v != 0))
  );
  for (row, source) in shadow
    .as_chunks::<256>()
    .0
    .iter()
    .zip(blurred.as_chunks::<256>().0)
  {
    for (pixel, reference) in row[128..]
      .as_chunks::<4>()
      .0
      .iter()
      .zip(source.as_chunks::<4>().0)
    {
      assert_eq!(*pixel, [0, 0, 0, reference[3]]);
    }
  }
}
