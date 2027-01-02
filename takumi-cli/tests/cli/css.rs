//! Integration tests for `takumi css` and unsupported-property warning hints.

use std::process::Command;

use serde_json::Value;

use crate::common::{TempDir, image};

fn takumi_css(args: &[&str]) -> (bool, String, String) {
  let output = Command::new(env!("CARGO_BIN_EXE_takumi"))
    .args([&["css"], args].concat())
    .output()
    .expect("runs takumi css");
  (
    output.status.success(),
    String::from_utf8_lossy(&output.stdout).into_owned(),
    String::from_utf8_lossy(&output.stderr).into_owned(),
  )
}

#[test]
fn css_overview_fits_within_80_columns_and_lists_sections() {
  let (ok, stdout, stderr) = takumi_css(&[]);
  assert!(ok, "{stderr}");
  assert!(stdout.contains("Supported CSS in Takumi"), "{stdout}");
  assert!(
    stdout.contains("the same table that parses your CSS"),
    "{stdout}"
  );
  assert!(stdout.contains("box-shadow"), "{stdout}");
  assert!(stdout.contains("box-sizing *"), "{stdout}");
  assert!(stdout.contains("At-rules"), "{stdout}");
  assert!(stdout.contains("Selectors"), "{stdout}");
  assert!(stdout.contains("Units"), "{stdout}");
  assert!(stdout.contains("Functions"), "{stdout}");

  for line in stdout.lines() {
    assert!(
      line.chars().count() <= 80,
      "line exceeds 80 columns ({} chars): {line}",
      line.chars().count()
    );
  }
}

#[test]
fn css_single_property_and_prefix_lookup() {
  let (ok, shadow, stderr) = takumi_css(&["box-shadow"]);
  assert!(ok, "{stderr}");
  assert!(shadow.contains("box-shadow"), "{shadow}");
  assert!(shadow.contains("Default"), "{shadow}");
  assert!(shadow.contains("Inherited"), "{shadow}");
  assert!(shadow.contains("Example"), "{shadow}");

  let (ok, grid, stderr) = takumi_css(&["grid"]);
  assert!(ok, "{stderr}");
  assert!(grid.contains("grid-template-columns"), "{grid}");
  assert!(grid.contains("subgrid"), "{grid}");

  let (ok, webkit, stderr) = takumi_css(&["-webkit-text-stroke"]);
  assert!(ok, "{stderr}");
  assert!(webkit.contains("-webkit-text-stroke"), "{webkit}");
  assert!(webkit.contains("Example"), "{webkit}");
  assert!(
    webkit.contains("the same table that parses your CSS"),
    "{webkit}"
  );

  let (ok, block_size, stderr) = takumi_css(&["block-size"]);
  assert!(ok, "{stderr}");
  assert!(
    block_size.contains("height in horizontal text"),
    "{block_size}"
  );
  assert!(block_size.contains("auto"), "{block_size}");

  let (ok, pad_start, stderr) = takumi_css(&["padding-inline-start"]);
  assert!(ok, "{stderr}");
  assert!(
    pad_start.contains("padding-left in LTR, padding-right in RTL"),
    "{pad_start}"
  );
  assert!(pad_start.contains("0px"), "{pad_start}");
}

#[test]
fn css_unsupported_property_suggests_nearest_and_flags_inert() {
  let (ok, blur, stderr) = takumi_css(&["backdrop-blur"]);
  assert!(ok, "{stderr}");
  assert!(blur.contains("not supported"), "{blur}");
  assert!(blur.contains("backdrop-filter"), "{blur}");

  let (ok, scroll, stderr) = takumi_css(&["scroll-behavior"]);
  assert!(ok, "{stderr}");
  assert!(scroll.contains("ignored silently"), "{scroll}");

  let (ok, trans, stderr) = takumi_css(&["transition"]);
  assert!(ok, "{stderr}");
  assert!(trans.contains("@starting-style"), "{trans}");

  let (ok, starting, stderr) = takumi_css(&["@starting-style"]);
  assert!(ok, "{stderr}");
  assert!(
    starting.contains("@starting-style  (supported)"),
    "{starting}"
  );
}

#[test]
fn css_at_rules_selectors_units_and_functions() {
  let (ok, at_rules, stderr) = takumi_css(&["@page"]);
  assert!(ok, "{stderr}");
  assert!(at_rules.contains("@page"), "{at_rules}");
  assert!(at_rules.contains("supported"), "{at_rules}");

  let (ok, sel, stderr) = takumi_css(&[":has"]);
  assert!(ok, "{stderr}");
  assert!(sel.contains(":has"), "{sel}");

  let (ok, units, stderr) = takumi_css(&["dvh"]);
  assert!(ok, "{stderr}");
  assert!(units.contains("dvh"), "{units}");

  let (ok, funcs, stderr) = takumi_css(&["env()"]);
  assert!(ok, "{stderr}");
  assert!(funcs.contains("Not supported"), "{funcs}");
}

#[test]
fn css_json_outputs_structured_catalog_and_queries() {
  let (ok, stdout, stderr) = takumi_css(&["--json"]);
  assert!(ok, "{stderr}");
  let parsed: Value = serde_json::from_str(&stdout).expect("valid JSON");
  assert!(
    parsed["properties"]
      .as_array()
      .is_some_and(|a| a.len() > 250)
  );
  assert!(parsed["at_rules"].as_array().is_some_and(|a| !a.is_empty()));
  assert!(parsed["units"].as_array().is_some_and(|a| !a.is_empty()));
  assert!(
    parsed["functions"]
      .as_array()
      .is_some_and(|a| !a.is_empty())
  );

  let (ok, q_out, q_err) = takumi_css(&["backdrop-blur", "--json"]);
  assert!(ok, "{q_err}");
  let q_val: Value = serde_json::from_str(&q_out).expect("valid JSON");
  assert_eq!(q_val["kind"], "unsupported");
  assert!(
    q_val["nearest"]
      .as_str()
      .is_some_and(|s| s.contains("backdrop-filter"))
  );
}

#[test]
fn help_mentions_css_command_and_unsupported_warning_points_to_it() {
  let dir = TempDir::new("css-help");
  let help = dir.takumi(&["--help"]);
  let help_text = String::from_utf8_lossy(&help.stdout);
  assert!(help.status.success(), "{help_text}");
  assert!(help_text.contains("takumi css"), "{help_text}");

  let (output, _dir) = image(
    "css-warn-hint",
    "<div style=\"backdrop-blur: 8px\">Hi</div>",
    &[],
  );
  let stderr = String::from_utf8_lossy(&output.stderr);
  assert!(output.status.success(), "{stderr}");
  assert!(stderr.contains("backdrop-filter"), "{stderr}");
  assert!(stderr.contains("takumi css backdrop-blur"), "{stderr}");
}
