//! `takumi css`: answers what CSS properties, values, rules, selectors, units, and functions
//! Takumi supports, directly from the engine's own tables.

use std::error::Error;

use clap::Args;
use takumi_core::style::css_catalog::{
  AtRuleEntry, CssCatalog, CssGroupId, CssQueryResult, FunctionGroup, PropertyEntry, PropertyKind,
  SelectorEntry, UnitGroup, catalog, lookup,
};

const WIDTH: usize = 80;
const LABEL_COL: usize = 11;

#[derive(Args)]
#[command(
  about = "List supported CSS properties, values, at-rules, selectors, units, and functions"
)]
pub(crate) struct CssArgs {
  /// Property, prefix, @rule, :selector, unit, function, or category (`at-rules`, `selectors`, `units`, `functions`).
  #[arg(allow_hyphen_values = true)]
  query: Option<String>,

  /// Emit structured JSON instead of formatted text.
  #[arg(long)]
  json: bool,
}

impl CssArgs {
  pub(crate) fn run(self) -> Result<(), Box<dyn Error>> {
    let cat = catalog();

    match (self.query, self.json) {
      (None, true) => {
        println!("{}", serde_json::to_string_pretty(&cat)?);
      }
      (Some(query), true) => {
        let result = lookup(&cat, &query);
        println!("{}", serde_json::to_string_pretty(&result)?);
      }
      (None, false) => {
        print!("{}", format_overview(&cat));
      }
      (Some(query), false) => {
        let result = lookup(&cat, &query);
        print!("{}", format_result(&result, cat.engine_version));
      }
    }

    Ok(())
  }
}

fn provenance_line(engine_version: &str) -> String {
  format!(
    "From takumi {} (core {engine_version}), the same table that parses your CSS.",
    env!("CARGO_PKG_VERSION")
  )
}

fn format_overview(cat: &CssCatalog) -> String {
  let mut out = format!(
    "Supported CSS in Takumi ({} properties)\n{}\n\n",
    cat.properties.len(),
    provenance_line(cat.engine_version)
  );

  for &group in CssGroupId::ALL {
    let props: Vec<&PropertyEntry> = cat
      .properties
      .iter()
      .filter(|p| p.group == group.slug())
      .collect();
    if props.is_empty() {
      continue;
    }

    out.push_str(&format!("{} ({})\n", group.title(), props.len()));
    let labels: Vec<String> = props
      .iter()
      .map(|prop| {
        if prop.note.is_some() {
          format!("{} *", prop.name)
        } else {
          prop.name.to_owned()
        }
      })
      .collect();
    let max_label = labels.iter().map(String::len).max().unwrap_or(0);
    let (cols, col_width) = if max_label >= 25 {
      (2usize, 38usize)
    } else {
      (3usize, 26usize)
    };
    for row in labels.chunks(cols) {
      out.push_str("  ");
      for (idx, label) in row.iter().enumerate() {
        if idx + 1 < row.len() {
          out.push_str(&format!("{label:<col_width$}"));
        } else {
          out.push_str(label);
        }
      }
      out.push('\n');
    }
    out.push('\n');
  }

  let supported_rules: Vec<&str> = cat
    .at_rules
    .iter()
    .filter(|r| r.supported)
    .map(|r| r.name)
    .collect();
  write_kv(
    &mut out,
    "At-rules",
    &format!("{} @import*", supported_rules.join(" ")),
  );
  write_kv(
    &mut out,
    "Selectors",
    ":is() :where() :not() :has() :nth-child(An+B of S) :lang() :dir() ::before ::after + 9 form states (interactive states never match)",
  );
  let all_units: Vec<&str> = cat
    .units
    .iter()
    .flat_map(|g| g.units.iter().copied())
    .collect();
  write_kv(&mut out, "Units", &all_units.join(" "));
  let fn_cats: Vec<String> = cat
    .functions
    .iter()
    .map(|g| {
      if g.functions.len() <= 4 {
        g.functions.join(" ")
      } else {
        format!("{} ({})", g.category.to_lowercase(), g.functions.len())
      }
    })
    .collect();
  write_kv(&mut out, "Functions", &fn_cats.join(" · "));

  out.push('\n');
  out.push_str("* differs from browsers. Run `takumi css <name>` for values and examples,\n");
  out.push_str("  or `takumi css at-rules | selectors | units | functions`.\n");
  out
}

fn format_result(result: &CssQueryResult, engine_version: &str) -> String {
  let mut out = String::new();
  match result {
    CssQueryResult::Property {
      matched_alias,
      property,
      related,
      ..
    } => {
      format_property_card(&mut out, property, matched_alias.as_deref());
      if !related.is_empty() {
        out.push('\n');
        out.push_str(&format!(
          "Related {}-* properties ({})\n",
          property.name,
          related.len()
        ));
        format_property_table(&mut out, related);
      }
    }
    CssQueryResult::Properties { query, matches } => {
      out.push_str(&format!("{query} ({} properties)\n", matches.len()));
      format_property_table(&mut out, matches);
    }
    CssQueryResult::AtRules { rules, .. } => {
      format_at_rules(&mut out, rules);
    }
    CssQueryResult::Selectors { selectors, .. } => {
      format_selectors(&mut out, selectors);
    }
    CssQueryResult::Units { units, .. } => {
      format_units(&mut out, units);
    }
    CssQueryResult::Functions {
      functions,
      unsupported,
      ..
    } => {
      format_functions(&mut out, functions, unsupported);
    }
    CssQueryResult::Unsupported {
      query,
      inert,
      nearest,
      note,
      suggestions,
    } => {
      if *inert {
        out.push_str(&format!("{query}  (not supported, ignored silently)\n"));
      } else {
        out.push_str(&format!("{query}  (not supported)\n"));
      }
      if let Some(nearest) = nearest {
        write_kv(&mut out, "Nearest", nearest);
      }
      if let Some(note) = note {
        write_kv(&mut out, "Note", note);
      }
      if !suggestions.is_empty() {
        write_kv(&mut out, "Similar", &suggestions.join(", "));
      }
    }
  }
  out.push('\n');
  out.push_str(&provenance_line(engine_version));
  out.push('\n');
  out
}

/// Short CLI hint appended to unsupported-property render warnings.
pub(crate) fn unsupported_warning_hint(property: &str) -> String {
  let cat = catalog();
  match lookup(&cat, property) {
    CssQueryResult::Unsupported {
      nearest: Some(nearest),
      ..
    } => format!("Use `{nearest}` instead, or run `takumi css {property}`."),
    _ => format!("Run `takumi css {property}` to check supported properties."),
  }
}

fn format_property_card(out: &mut String, prop: &PropertyEntry, matched_alias: Option<&str>) {
  out.push_str(&format!("{}  ({})\n\n", prop.name, prop.group_title));
  if let Some(alias) = matched_alias {
    write_kv(out, "Alias", &format!("{alias} -> {}", prop.name));
  }
  write_kv(out, "Values", &prop.values);
  if let Some((ltr, rtl)) = prop.logical_ltr_rtl {
    write_kv(out, "Same as", &format!("{ltr} in LTR, {rtl} in RTL"));
  } else if prop.kind == PropertyKind::Shorthand && prop.sets.len() == 1 {
    let target = if prop.name.contains("block") || prop.name.contains("inline") {
      format!("{} in horizontal text", prop.sets[0])
    } else {
      prop.sets[0].to_owned()
    };
    write_kv(out, "Same as", &target);
  }
  if let Some(initial) = &prop.initial {
    write_kv(out, "Default", initial);
    write_kv(out, "Inherited", if prop.inherited { "yes" } else { "no" });
  } else if !prop.sets.is_empty() {
    write_kv(out, "Sets", &prop.sets.join(", "));
  }
  if !prop.aliases.is_empty() {
    write_kv(out, "Aliases", &prop.aliases.join(", "));
  }
  if let Some(note) = prop.note {
    write_kv(out, "Note", note);
  }
  if let Some(example) = prop.example {
    write_kv(out, "Example", example);
  }
}

fn format_property_table(out: &mut String, props: &[PropertyEntry]) {
  let name_width = props
    .iter()
    .map(|p| p.name.len())
    .max()
    .unwrap_or(16)
    .clamp(16, 26);

  for prop in props {
    let prefix_len = 2 + name_width + 2;
    let max_val_width = WIDTH.saturating_sub(prefix_len).max(24);
    let summary = if let Some(note) = prop.note {
      format!("{} — {}", prop.values, note)
    } else {
      prop.values.clone()
    };
    let wrapped = wrap_text(&summary, max_val_width);
    for (idx, line) in wrapped.iter().enumerate() {
      if idx == 0 {
        out.push_str(&format!("  {:<name_width$}  {line}\n", prop.name));
      } else {
        out.push_str(&format!("{:prefix_len$}{line}\n", ""));
      }
    }
  }
}

fn format_at_rules(out: &mut String, rules: &[AtRuleEntry]) {
  for rule in rules {
    let status = if rule.supported {
      "supported"
    } else {
      "not supported"
    };
    out.push_str(&format!("{}  ({status})\n", rule.name));
    write_kv(out, "Summary", rule.summary);
    if let Some(note) = rule.note {
      write_kv(out, "Note", note);
    }
    if let Some(example) = rule.example {
      write_kv(out, "Example", example);
    }
    out.push('\n');
  }
}

fn format_selectors(out: &mut String, selectors: &[SelectorEntry]) {
  for sel in selectors {
    let status = if sel.supported {
      "supported"
    } else {
      "never matches"
    };
    out.push_str(&format!("{}  ({status})\n", sel.name));
    write_kv(out, "Note", sel.note);
  }
}

fn format_units(out: &mut String, units: &[UnitGroup]) {
  for group in units {
    out.push_str(&format!("{}\n", group.category));
    write_kv(out, "Units", &group.units.join(" "));
    write_kv(out, "Note", group.note);
  }
}

fn format_functions(
  out: &mut String,
  functions: &[FunctionGroup],
  unsupported: &[takumi_core::style::css_catalog::UnsupportedHint],
) {
  for group in functions {
    out.push_str(&format!("{}\n", group.category));
    write_kv(out, "Functions", &group.functions.join(" "));
    write_kv(out, "Note", group.note);
  }
  if !unsupported.is_empty() {
    out.push_str("Not supported\n");
    for hint in unsupported {
      write_kv(
        out,
        hint.name,
        &format!("{} — nearest: {}", hint.note, hint.nearest),
      );
    }
  }
}

fn write_kv(out: &mut String, label: &str, value: &str) {
  let indent = LABEL_COL + 2;
  let max_width = WIDTH.saturating_sub(indent).max(24);
  let lines = wrap_text(value, max_width);
  for (idx, line) in lines.iter().enumerate() {
    if idx == 0 {
      if label.len() >= LABEL_COL {
        out.push_str(&format!("  {label} {line}\n"));
      } else {
        out.push_str(&format!("  {label:<LABEL_COL$}{line}\n"));
      }
    } else {
      out.push_str(&format!("{:indent$}{line}\n", ""));
    }
  }
}

fn wrap_text(text: &str, max_width: usize) -> Vec<String> {
  let mut lines = Vec::new();
  let mut current = String::new();
  for word in text.split_whitespace() {
    if current.is_empty() {
      current.push_str(word);
    } else if current.len() + 1 + word.len() <= max_width {
      current.push(' ');
      current.push_str(word);
    } else {
      lines.push(current);
      current = word.to_owned();
    }
  }
  if !current.is_empty() {
    lines.push(current);
  }
  if lines.is_empty() {
    lines.push(String::new());
  }
  lines
}
