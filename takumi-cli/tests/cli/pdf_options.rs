//! Runs `takumi pdf` with the options that say what a PDF is: its standards, metadata, and
//! attachments. The goldens in `tests/fixtures-generated/` pin an invoice in each standard.

use std::{
  fs,
  path::{Path, PathBuf},
  process::{Command, Output},
};

use crate::common::TempDir;
use crate::golden::zero_producer_version;

fn fixture(name: &str) -> PathBuf {
  Path::new(env!("CARGO_MANIFEST_DIR"))
    .join("tests/fixtures/invoice")
    .join(name)
}

fn run(input: &Path, output: &Path, args: &[&str]) -> Output {
  Command::new(env!("CARGO_BIN_EXE_takumi"))
    .arg("pdf")
    .arg(input)
    .arg("-o")
    .arg(output)
    .args(args)
    .output()
    .expect("runs takumi")
}

/// Renders the invoice into the golden `name` and returns its bytes as text.
fn render_golden(name: &str, args: &[&str]) -> String {
  let output = Path::new(env!("CARGO_MANIFEST_DIR"))
    .join("tests/fixtures-generated")
    .join(format!("{name}.pdf"));
  let result = run(&fixture("invoice.html"), &output, args);

  assert!(
    result.status.success(),
    "{}",
    String::from_utf8_lossy(&result.stderr)
  );

  let mut pdf = fs::read(&output).expect("reads the PDF");

  zero_producer_version(&mut pdf);
  fs::write(&output, &pdf).expect("writes the PDF");
  String::from_utf8_lossy(&pdf).into_owned()
}

fn assert_holds(pdf: &str, wanted: &[&str]) {
  for wanted in wanted {
    assert!(pdf.contains(wanted), "the PDF holds no `{wanted}`");
  }
}

#[test]
fn an_invoice_is_pdf_a3_with_its_xml_attached() {
  let attachment = format!(
    "{};name=billing.xml;mimeType=text/xml;description=Invoice data;relationship=alternative",
    fixture("invoice.xml").display()
  );
  let pdf = render_golden(
    "invoice-a3b",
    &[
      "--standard",
      "3b",
      "--creation-date",
      "2026-08-06",
      "--attach",
      &attachment,
    ],
  );

  assert_holds(
    &pdf,
    &[
      "<pdfaid:part>3</pdfaid:part>",
      "<pdfaid:conformance>B</pdfaid:conformance>",
      "Invoice 1042",
      "Acme Ltd",
      "Design work for August",
      "<pdf:Keywords>invoice, design",
      "billing.php",
      "en-GB",
      "2026-08-06",
      "billing.xml",
      "/AFRelationship/Alternative",
    ],
  );
}

#[test]
fn a_tagged_invoice_is_pdf_ua1_and_flags_win_over_the_head() {
  let pdf = render_golden(
    "invoice-ua1",
    &[
      "--standard",
      "ua1",
      "--title",
      "Invoice for Globex",
      "--author",
      "Billing",
    ],
  );

  assert_holds(
    &pdf,
    &[
      "<pdfuaid:part>1</pdfuaid:part>",
      "Invoice for Globex",
      "Billing",
      "/StructTreeRoot",
    ],
  );
  assert!(!pdf.contains("Acme Ltd"));
}

#[test]
fn no_tagged_leaves_out_the_structure() {
  let temp = TempDir::new("no-tagged");
  let output = temp.join("out.pdf");
  let result = run(&fixture("invoice.html"), &output, &["--no-tagged"]);

  assert!(result.status.success(), "{result:?}");

  let pdf = fs::read(&output).expect("reads the PDF");

  assert!(!String::from_utf8_lossy(&pdf).contains("/StructTreeRoot"));
}

#[test]
fn standards_that_cannot_be_met_together_are_a_usage_error() {
  let temp = TempDir::new("standards");
  let output = temp.join("out.pdf");
  let refused: [&[&str]; 5] = [
    &["--standard", "3b", "--standard", "2b"],
    &["--standard", "4", "--standard", "ua1"],
    &["--standard", "3b", "--standard", "ua2"],
    &["--standard", "ua1", "--no-tagged"],
    &["--standard", "1b"],
  ];

  for args in refused {
    let result = run(&fixture("invoice.html"), &output, args);

    assert_eq!(result.status.code(), Some(2), "{args:?}: {result:?}");
    assert!(!output.exists());
  }
}

#[test]
fn an_attachment_that_cannot_be_read_names_the_flag() {
  let temp = TempDir::new("attach");
  let output = temp.join("out.pdf");
  let missing = run(&fixture("invoice.html"), &output, &["--attach", "no.xml"]);
  let misspelt = run(
    &fixture("invoice.html"),
    &output,
    &["--attach", "no.xml;mime=text/xml"],
  );

  assert_eq!(missing.status.code(), Some(1), "{missing:?}");
  assert!(String::from_utf8_lossy(&missing.stderr).contains("`--attach no.xml`"));
  assert_eq!(misspelt.status.code(), Some(2), "{misspelt:?}");
}

#[test]
fn a_page_background_takes_a_css_color() {
  let dir = TempDir::new("pdf-background");
  let out = dir.join("colored.pdf");
  let input = fixture("invoice.html");
  assert!(
    run(&input, &out, &["--background", "rebeccapurple"])
      .status
      .success()
  );
  let rejected = run(&input, &out, &["--background", "unknown-color"]);
  assert_eq!(rejected.status.code(), Some(2));
  assert!(String::from_utf8_lossy(&rejected.stderr).contains("is not a CSS color"));
}
