use std::{env, fs, process::Command};

use crate::common::TempDir;

#[test]
fn dry_run_uses_the_install_record_beside_the_executable() {
  let root = TempDir::beside_takumi("upgrade");
  let bin = env::consts::EXE_EXTENSION;
  let exe = root.join("bin/takumi").with_extension(bin);
  fs::create_dir(root.join("bin")).unwrap();
  // A copy would be open for writing, and a process another test starts meanwhile keeps it open.
  fs::hard_link(env!("CARGO_BIN_EXE_takumi"), &exe).unwrap();
  let record = serde_json::json!({"installs":{"takumi-cli 0.1.0 (registry+https://github.com/rust-lang/crates.io-index)":{"bins":[exe.file_name().unwrap().to_str().unwrap()]}}});
  fs::write(root.join(".crates2.json"), record.to_string()).unwrap();
  let output = Command::new(exe)
    .args(["upgrade", "--dry-run"])
    .output()
    .unwrap();
  assert!(
    output.status.success(),
    "{}",
    String::from_utf8_lossy(&output.stderr)
  );
  let command = String::from_utf8(output.stdout).unwrap();
  assert!(
    command.starts_with("cargo install --locked --registry crates-io takumi-cli --root "),
    "{command}"
  );
}
