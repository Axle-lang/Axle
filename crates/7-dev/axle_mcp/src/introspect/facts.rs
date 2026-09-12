//! Layer: L4 — Handlers.
//!
//! The sema *facts* stamped on each function — exactly what codegen reads
//! to choose LLVM attributes (the "sema decides, codegen reads" contract).
//! This is where the agent learns what a function *does at runtime*: does
//! it throw, allocate in the arena, get inlined, transfer an owned string.
//!
//! Entry: `render(unit, fn_filter)` — all functions, or one by name.

use serde_json::{json, Value};

use axle_hir::{HirFunction, HirFunctionKind};

use axle_sema::pretty::pretty_type;

use crate::compile::Unit;
use crate::envelope::{Envelope, Verdict};

/// The kind of function, as a stable lowercase tag.
fn kind_tag(kind: &HirFunctionKind) -> &'static str {
    match kind {
        HirFunctionKind::Free => "free",
        HirFunctionKind::Method { .. } => "method",
        HirFunctionKind::StaticMethod { .. } => "static_method",
        HirFunctionKind::Constructor { .. } => "constructor",
        HirFunctionKind::Destructor { .. } => "destructor",
    }
}

/// The full fact record codegen consumes for one function.
fn facts_of(unit: &Unit, f: &HirFunction) -> Value {
    let types = &unit.hir.types;
    json!({
        "name": f.name,
        "kind": kind_tag(&f.kind),
        "is_async": f.is_async,
        "is_native": f.is_native,
        "is_inline": f.is_inline,
        "may_throw": f.may_throw,
        "returns_owned_string": f.returns_owned_string,
        "uses_arena": f.uses_arena,
        "ctor_inits_all": f.ctor_inits_all,
        "tail_expr_returns": f.tail_expr_returns,
        "inline_hint": format!("{:?}", f.inline_hint),
        "fp_mode": format!("{:?}", f.fp_mode),
        "return_type": pretty_type(types, &f.return_type),
        "effective_return_type": pretty_type(types, &f.effective_return_type),
        "throws": f.throws.iter().map(|t| pretty_type(types, t)).collect::<Vec<_>>(),
        "params": f.params.len(),
        "locals": f.locals.len(),
    })
}

/// Emit facts for every function, or just the one named by `fn_filter`.
pub fn render(unit: &Unit, fn_filter: Option<&str>) -> Envelope {
    let hir = &unit.hir;
    match fn_filter {
        Some(name) => match hir.functions.iter().find(|f| f.name == name) {
            Some(f) => Envelope::pass(format!("facts of `{name}`"))
                .with_data(json!({ "functions": [facts_of(unit, f)] })),
            None => Envelope::new(Verdict::Empty, format!("no function `{name}`")),
        },
        None => {
            let functions: Vec<Value> = hir.functions.iter().map(|f| facts_of(unit, f)).collect();
            Envelope::pass(format!("facts of {} function(s)", functions.len()))
                .with_data(json!({ "functions": functions }))
        }
    }
}
