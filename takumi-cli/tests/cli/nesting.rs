//! Renders nested documents while the main thread has the 1 MiB of stack that Windows gives it.

use std::{fs, process::Command};

use crate::common::TempDir;

#[test]
fn draws_a_deep_document_with_a_small_main_stack() {
  let dir = TempDir::new("nesting");
  let input = dir.join("deep.html");
  fs::write(
    &input,
    format!("{}text{}", "<div>".repeat(500), "</div>".repeat(500)),
  )
  .unwrap();

  for (command, extension) in [("image", "png"), ("pdf", "pdf")] {
    let result = Command::new("sh")
      .arg("-c")
      .arg("ulimit -s 1024 && exec \"$0\" \"$@\"")
      .arg(env!("CARGO_BIN_EXE_takumi"))
      .arg(command)
      .arg(&input)
      .arg("-o")
      .arg(dir.join(format!("deep.{extension}")))
      .output()
      .unwrap();

    assert!(
      result.status.success(),
      "{command}: {}",
      String::from_utf8_lossy(&result.stderr)
    );
  }
}
