use std::{env, fs, path::PathBuf};

fn main() {
  println!("cargo:rerun-if-changed=src/html/entities.txt");
  if env::var_os("CARGO_FEATURE_HTML").is_some() {
    println!("cargo:rerun-if-changed=src/html/presets.json");
    pack_presets(PathBuf::from(env::var_os("OUT_DIR").unwrap()));
    pack_entities(PathBuf::from(env::var_os("OUT_DIR").unwrap()));
  }
}

/// Each name from <https://html.spec.whatwg.org/entities.json> appears once. A trailing
/// semicolon marks one that requires it. The remaining fields are hexadecimal code points.
fn pack_entities(out: PathBuf) {
  let mut data = Vec::new();
  let mut offsets = Vec::new();
  let mut previous = "";
  let mut longest = 0;
  let mut unterminated = 0;

  for (index, line) in include_str!("src/html/entities.txt").lines().enumerate() {
    let mut fields = line.split_ascii_whitespace();
    let spelling = fields.next().unwrap();
    let name = spelling.trim_end_matches(';');
    let required = spelling != name;
    let chars: String = fields
      .map(|hex| char::from_u32(u32::from_str_radix(hex, 16).unwrap()).unwrap())
      .collect();
    assert!(name.is_ascii() && name > previous);
    assert!(name.len() <= 31 && (1..=8).contains(&chars.len()));
    longest = longest.max(name.len());
    if !required {
      unterminated = unterminated.max(name.len());
    }

    // Blocks begin with a complete name so the reader can binary-search their first entries.
    let shared = if index.is_multiple_of(16) {
      offsets.push(u16::try_from(data.len()).unwrap());
      0
    } else {
      name
        .bytes()
        .zip(previous.bytes())
        .take_while(|(a, b)| a == b)
        .count()
    };
    let suffix = &name.as_bytes()[shared..];
    data.push(((shared as u8) << 3) | (chars.len() as u8 - 1));
    data.push(suffix.len() as u8 | (u8::from(required) << 7));
    data.extend_from_slice(suffix);
    data.extend_from_slice(chars.as_bytes());
    previous = name;
  }
  offsets.push(u16::try_from(data.len()).unwrap());

  fs::write(out.join("entities.bin"), data).unwrap();
  fs::write(
    out.join("entities.rs"),
    format!(
      "const OFFSETS: &[u16] = &{offsets:?};\n\
     pub(super) const LONGEST_NAME: usize = {longest};\n\
     pub(super) const LONGEST_UNTERMINATED_NAME: usize = {unterminated};\n"
    ),
  )
  .unwrap();
}

// The numeric values in the built-in JSX table are all lengths.
fn pack_presets(out: PathBuf) {
  let groups: serde_json::Map<String, serde_json::Value> =
    serde_json::from_str(include_str!("src/html/presets.json")).unwrap();
  let mut entries = String::new();
  for (tags, style) in groups {
    let mut css = String::new();
    for (key, value) in style.as_object().unwrap() {
      for c in key.chars() {
        if c.is_ascii_uppercase() {
          css.push('-');
        }
        css.push(c.to_ascii_lowercase());
      }
      css.push(':');
      match value {
        serde_json::Value::String(s) => css.push_str(s),
        serde_json::Value::Number(n) => {
          css.push_str(&n.to_string());
          if n.as_u64() != Some(0) {
            css.push_str("px");
          }
        }
        _ => panic!("invalid preset {tags}"),
      }
      css.push(';');
    }
    for tag in tags.split_ascii_whitespace() {
      entries.push_str(&format!("({tag:?}, {css:?}),"));
    }
  }
  fs::write(
    out.join("presets.rs"),
    format!("presets!(jsx_preset, JSX_PRESETS, {entries});"),
  )
  .unwrap();
}
