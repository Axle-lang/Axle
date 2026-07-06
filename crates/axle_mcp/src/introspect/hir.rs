//! Layer: L4 — Handlers.
//!
//! Filtered HIR views. `summary` reads structured fields off each
//! `HirFunction` (cheap, a few hundred tokens); `fn:<name>` slices that
//! one function out of the `pretty_hir` dump by its list index; `full`
//! returns the whole dump under a byte budget.
//!
//! Entry: `render(unit, mode)`.

use crate::compile::Unit;
use crate::envelope::{Envelope, Verdict};
use crate::error_model::ErrorInfo;
use crate::introspect::{clamp, Budget};
use axle_hir::{HirProgram, HirTypeDef};
use axle_sema::pretty::{pretty_hir, pretty_type};
use serde_json::{json, Value};

/// Route a HIR query to its mode. An empty mode defaults to `summary`.
pub fn render(unit: &Unit, mode: &str, budget: &Budget) -> Envelope {
    let hir = &unit.hir;
    if mode.is_empty() || mode == "summary" {
        return summary(hir);
    }
    if let Some(name) = mode.strip_prefix("fn:") {
        return one_function(hir, name);
    }
    if mode == "full" {
        return full(hir, budget);
    }
    Envelope::new(
        Verdict::Fail,
        format!("unknown hir mode `{mode}` (expected: summary | fn:<name> | full)"),
    )
    .with_error(ErrorInfo::tool(
        "E_BAD_MODE",
        format!("unknown hir mode `{mode}`"),
    ))
}

/// The name carried by any `HirTypeDef` variant.
fn type_def_name(def: &HirTypeDef) -> &str {
    match def {
        HirTypeDef::Struct { name, .. }
        | HirTypeDef::Class { name, .. }
        | HirTypeDef::Trait { name, .. }
        | HirTypeDef::Enum { name, .. }
        | HirTypeDef::Alias { name, .. } => name,
    }
}

fn summary(hir: &HirProgram) -> Envelope {
    let functions: Vec<Value> = hir
        .functions
        .iter()
        .map(|f| {
            json!({
                "name": f.name,
                "params": f.params.len(),
                "locals": f.locals.len(),
                "returns": pretty_type(&hir.types, &f.return_type),
                "may_throw": f.may_throw,
                "uses_arena": f.uses_arena,
            })
        })
        .collect();
    let types: Vec<Value> = hir
        .types
        .iter()
        .map(|(id, def)| json!({ "id": id.0, "name": type_def_name(def) }))
        .collect();
    let summary = format!(
        "{} function(s), {} type(s)",
        hir.functions.len(),
        hir.types.len()
    );
    Envelope::pass(summary).with_data(json!({ "functions": functions, "types": types }))
}

fn one_function(hir: &HirProgram, name: &str) -> Envelope {
    let Some(index) = hir.functions.iter().position(|f| f.name == name) else {
        return Envelope::new(Verdict::Empty, format!("no function `{name}`"));
    };
    let dump = pretty_hir(hir);
    match slice_function(&dump, index) {
        Some(block) => {
            Envelope::pass(format!("HIR of `{name}`")).with_data(json!({ "hir": block }))
        }
        None => Envelope::new(Verdict::Empty, format!("HIR of `{name}` not found in dump")),
    }
}

fn full(hir: &HirProgram, budget: &Budget) -> Envelope {
    let dump = pretty_hir(hir);
    let (text, truncated) = clamp(&dump, budget.full_bytes);
    Envelope::pass(format!("full HIR — {} function(s)", hir.functions.len()))
        .with_data(json!({ "hir": text }))
        .truncated(truncated)
}

/// The function-list index a `pretty_hir` line introduces, if any: a line
/// shaped `    <digits>: …` at the four-space function-list indent.
fn header_index(line: &str) -> Option<usize> {
    let rest = line.strip_prefix("    ")?;
    if rest.starts_with(' ') {
        return None;
    }
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    if digits.is_empty() {
        return None;
    }
    let after = &rest[digits.len()..];
    if after.starts_with(": ") {
        digits.parse().ok()
    } else {
        None
    }
}

/// Slice the `pretty_hir` block for the function at list index `target`:
/// from its `    <target>: ` header up to the next function header or the
/// `  ],` that closes the functions list.
fn slice_function(dump: &str, target: usize) -> Option<String> {
    let lines: Vec<&str> = dump.lines().collect();
    let mut start: Option<usize> = None;
    for (i, line) in lines.iter().enumerate() {
        match header_index(line) {
            Some(index) => {
                if let Some(s) = start {
                    return Some(lines[s..i].join("\n"));
                }
                if index == target {
                    start = Some(i);
                }
            }
            None => {
                if let Some(s) = start {
                    if *line == "  ]," {
                        return Some(lines[s..i].join("\n"));
                    }
                }
            }
        }
    }
    start.map(|s| lines[s..].join("\n"))
}
