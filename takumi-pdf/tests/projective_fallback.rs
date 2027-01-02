use takumi_core::{
  Fonts, RenderOptions,
  diagnostics::Warnings,
  html::{FromHtmlOptions, parse_html},
  viewport::Viewport,
};
use takumi_pdf::render;

#[cfg(feature = "native-motion")]
#[test]
fn projective_transform_warns_once_and_renders_valid_pdf() {
  let html = r#"
    <div style="width:240px;height:140px;background:#ffffff;perspective:500px;display:flex;gap:12px;align-items:center;justify-content:center">
      <div style="width:60px;height:60px;background:#2563eb;transform:rotateY(35deg)"></div>
      <div style="width:60px;height:60px;background:#dc2626;transform:rotateX(35deg)"></div>
    </div>
  "#;
  let warnings = Warnings::default();
  let parsed = parse_html(html, FromHtmlOptions::default(), &warnings).expect("parse html");
  let fonts = Fonts::default();

  let mut options = RenderOptions::builder()
    .viewport(Viewport::new((240, 140)))
    .node(parsed.node)
    .fonts(&fonts)
    .build();
  options.warnings = warnings.clone();

  let pdf = render(options.into()).expect("render pdf");

  assert!(pdf.starts_with(b"%PDF-"), "expected PDF header");
  let list: Vec<String> = warnings.take().into_iter().map(|w| w.to_string()).collect();
  assert_eq!(
    list.len(),
    1,
    "expected 1 deduplicated perspective warning: {list:?}"
  );
  assert!(
    list[0].contains("perspective"),
    "unexpected warning: {:?}",
    list[0]
  );
}

#[cfg(not(feature = "native-motion"))]
#[test]
fn projective_transform_rejected_at_parse_without_native_motion() {
  let html = r#"
    <div style="width:240px;height:140px;background:#ffffff;perspective:500px">
      <div style="width:60px;height:60px;background:#2563eb;transform:rotateY(35deg)"></div>
    </div>
  "#;
  let warnings = Warnings::default();
  let parsed = parse_html(html, FromHtmlOptions::default(), &warnings).expect("parse html");
  let fonts = Fonts::default();
  let mut options = RenderOptions::builder()
    .viewport(Viewport::new((240, 140)))
    .node(parsed.node)
    .fonts(&fonts)
    .build();
  options.warnings = warnings.clone();

  let pdf = render(options.into()).expect("render pdf");
  assert!(pdf.starts_with(b"%PDF-"), "expected PDF header");
  let list: Vec<String> = warnings.take().into_iter().map(|w| w.to_string()).collect();
  assert!(!list.is_empty(), "expected parse warnings for 3D CSS");
}
