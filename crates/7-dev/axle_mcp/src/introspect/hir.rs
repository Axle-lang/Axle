//! Layer: L4 — Handlers.
//!
//! Filtered HIR views. `summary` reads structured fields off each
//! `HirFunction` (cheap, a few hundred tokens); `fn:<name>` slices that
//! one function out of the `pretty_hir` dump by its list index; `full`
//! returns the whole dump under a byte budget.
//!
//! Entry: `render(unit, mode)`.

use serde_json::{json, Value};

use axle_hir_core::verdict::SlotClass;

use axle_hir::pretty::{pretty_hir_with, pretty_stored_type, DumpDetail};
use axle_hir::program::{HirConstValue, HirGlobal, HirProgram, HirTypeDef};

use crate::compile::Unit;
use crate::envelope::{Envelope, Verdict};
use crate::error_model::ErrorInfo;
use crate::introspect::{clamp, Budget};

/// Route a HIR query to its mode. An empty mode defaults to `summary`.
pub fn render(unit: &Unit, mode: &str, budget: &Budget) -> Envelope {
    let hir = &unit.hir;
    if mode.is_empty() || mode == "summary" {
        return summary(hir);
    }
    if let Some(name) = mode.strip_prefix("fn:") {
        return one_function(hir, name, DumpDetail::CodeOnly);
    }
    // The same slice, plus what sema decided about it — the bounds-check
    // verdict, the element-count source, the narrowing witness and who proved
    // it. Separate from `fn:` because "what does this do" and "what did sema
    // conclude" are different questions and the second is far denser.
    if let Some(name) = mode.strip_prefix("why:") {
        return one_function(hir, name, DumpDetail::WithDecisions);
    }
    if mode == "full" {
        return full(hir, budget, DumpDetail::CodeOnly);
    }
    if mode == "full-decisions" {
        return full(hir, budget, DumpDetail::WithDecisions);
    }
    Envelope::new(
        Verdict::Fail,
        format!(
            "unknown hir mode `{mode}` \
             (expected: summary | fn:<name> | why:<name> | full | full-decisions)"
        ),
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
        | HirTypeDef::Exception { name, .. }
        | HirTypeDef::Trait { name, .. }
        | HirTypeDef::Enum { name, .. }
        | HirTypeDef::Alias { name, .. } => name,
    }
}

/// The lowercase kind tag plus layout counts of a type definition.
/// `variants` is `Some` only for an enum (structs/classes carry fields,
/// traits carry method signatures, aliases carry neither).
fn type_shape(def: &HirTypeDef) -> (&'static str, usize, usize, Option<usize>) {
    match def {
        HirTypeDef::Struct {
            fields, methods, ..
        } => ("struct", fields.len(), methods.len(), None),
        HirTypeDef::Class {
            fields, methods, ..
        } => ("class", fields.len(), methods.len(), None),
        HirTypeDef::Exception {
            fields, methods, ..
        } => ("exception", fields.len(), methods.len(), None),
        HirTypeDef::Trait { methods, .. } => ("trait", 0, methods.len(), None),
        HirTypeDef::Enum {
            variants, methods, ..
        } => ("enum", 0, methods.len(), Some(variants.len())),
        HirTypeDef::Alias { .. } => ("alias", 0, 0, None),
    }
}

/// One type row: identity, kind, and layout counts. `variants` appears
/// only for an enum.
fn type_json(id: u32, def: &HirTypeDef) -> Value {
    let (kind, fields, methods, variants) = type_shape(def);
    let mut row = json!({
        "id": id,
        "name": type_def_name(def),
        "kind": kind,
        "fields": fields,
        "methods": methods,
    });
    if let Some(count) = variants {
        row["variants"] = json!(count);
    }
    row
}

/// The compile-time-constant initialiser of a global as a compact scalar.
fn const_init_json(hir: &HirProgram, init: &HirConstValue) -> Value {
    match init {
        HirConstValue::Int(v) => json!(v),
        HirConstValue::Float(v) => json!(v),
        HirConstValue::Bool(b) => json!(b),
        HirConstValue::Char(c) => json!(c.to_string()),
        HirConstValue::Str(sid) => {
            json!(hir.strings.get(sid.index()).cloned().unwrap_or_default())
        }
    }
}

/// One global row: name, resolved type, and its constant initialiser.
fn global_json(hir: &HirProgram, g: &HirGlobal) -> Value {
    json!({
        "name": g.name,
        "ty": pretty_stored_type(&hir.types, &g.ty),
        "init": const_init_json(hir, &g.init),
    })
}

/// One function row. Locals are split by `slot_class`: `Direct` is
/// sema-proven immutable (never reassigned, address never taken), `Alloca`
/// is mutated or `&`-taken — the effective-immutability count codegen acts
/// on, not the source `const`/`let` keyword (dropped after lowering).
fn function_json(hir: &HirProgram, f: &axle_hir::program::HirFunction) -> Value {
    let immutable = f
        .locals
        .iter()
        .filter(|l| matches!(l.slot_class, SlotClass::Direct))
        .count();
    json!({
        "name": f.name,
        "params": f.params.len(),
        "locals_immutable": immutable,
        "locals_mutable": f.locals.len() - immutable,
        "returns": pretty_stored_type(&hir.types, &f.return_type),
        "may_throw": f.may_throw(),
        "uses_arena": f.uses_arena,
    })
}

fn summary(hir: &HirProgram) -> Envelope {
    let functions: Vec<Value> = hir
        .functions
        .iter()
        .map(|f| function_json(hir, f))
        .collect();
    let types: Vec<Value> = hir
        .types
        .iter()
        .map(|(id, def)| type_json(u32::from(*id), def))
        .collect();
    let globals: Vec<Value> = hir.globals.iter().map(|g| global_json(hir, g)).collect();
    let summary = format!(
        "{} function(s), {} type(s), {} global(s)",
        hir.functions.len(),
        hir.types.len(),
        hir.globals.len()
    );
    Envelope::pass(summary).with_data(json!({
        "functions": functions,
        "types": types,
        "globals": globals,
    }))
}

fn one_function(hir: &HirProgram, name: &str, detail: DumpDetail) -> Envelope {
    let Some(index) = hir.functions.iter().position(|f| f.name == name) else {
        return Envelope::new(Verdict::Empty, format!("no function `{name}`"));
    };
    let dump = pretty_hir_with(hir, detail);
    match slice_function(&dump, index) {
        Some(block) => {
            Envelope::pass(format!("HIR of `{name}`")).with_data(json!({ "hir": block }))
        }
        None => Envelope::new(Verdict::Empty, format!("HIR of `{name}` not found in dump")),
    }
}

fn full(hir: &HirProgram, budget: &Budget, detail: DumpDetail) -> Envelope {
    let dump = pretty_hir_with(hir, detail);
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
