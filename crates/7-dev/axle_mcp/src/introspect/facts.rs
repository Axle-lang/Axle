//! Layer: L4 — Handlers.
//!
//! The sema *facts* stamped on each function: the analysis verdicts and the
//! lowering decisions codegen reads in place of re-deriving them (the "sema
//! decides, codegen reads" contract). This is where the agent learns what a
//! function *does at runtime*: does it throw, allocate in the arena, get
//! inlined, transfer an owned string.
//!
//! Entry: `render(unit, fn_filter)` — all functions, or one by name.

use std::fmt::Debug;

use serde_json::{json, Value};

use axle_hir_core::verdict::HirFunctionKind;

use axle_hir::pretty::pretty_stored_type;
use axle_hir::program::HirFunction;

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

/// The classes a function can let out, by name, with `"<unnamed>"` standing for
/// an escape no class names (an `await`'s re-raise, an opaque callee).
fn escapes_of(unit: &Unit, escapes: &axle_hir_core::verdict::ErrorMask) -> Vec<String> {
    let types = &unit.hir.types;
    let mut named: Vec<String> = escapes
        .ranks()
        .map(|rank| match unit.hir.errors.class_at(rank) {
            Some(class) => pretty_stored_type(types, &axle_hir_core::ty::HirType::User(class)),
            None => format!("<rank {rank}>"),
        })
        .collect();
    if escapes.has_unnamed() {
        named.push("<unnamed>".to_string());
    }
    named
}

/// The full fact record codegen consumes for one function.
///
/// Taken apart by pattern with no `..`: a field added to [`HirFunction`] fails
/// this build until it is named on one side of the record or the other, which
/// is the only thing keeping a hand-written view level with the struct it
/// reports. Naming a field `_` is the decision that this record does not carry
/// it.
fn facts_of(unit: &Unit, f: &HirFunction) -> Value {
    let types = &unit.hir.types;
    let HirFunction {
        name,
        kind,
        machine,
        is_native,
        c_export,
        escapes,
        return_nullability,
        returns_owned_string,
        returned_storage,
        uses_arena,
        uses_arena_finalizers,
        ctor_inits_all,
        tail_expr_returns,
        inline_hint,
        fp_mode,
        heat,
        inline_request,
        wait,
        // The lowering stamps: the reads codegen makes in place of a spelling
        // test.
        link_symbol,
        upsert_role,
        intrinsic,
        atomic_lowering,
        accessor,
        receiver_retention,
        result_alias,
        unwind_owner,
        failure_record,
        call_convention,
        writes_when_called,
        trait_release_body,
        return_pointer_claim,
        result_window,
        self_abi,
        visibility,
        is_template_body,
        expanded_size,
        nonneg_locals,
        closure_env,
        frame_drops,
        frame_array_drops,
        machine_result_drop,
        returned_array_cleanup,
        type_params,
        return_type,
        effective_return_type,
        throws,
        params,
        locals,

        // Structure the body carries rather than a decision taken about it:
        // the ids, the span, the node tree (which has its own tools) and the
        // provenance of the body's arrival.
        id: _,
        crate_id: _,
        body: _,
        next_local_id: _,
        span: _,
        carried_body: _,
        split_from: _,
        entry_buffer_counts: _,
        reach,
    } = f;

    let mut record = json!({
        "name": name,
        "kind": kind_tag(kind),
        "machine": format!("{machine:?}"),
        "is_native": is_native,
        "c_export": c_export,
        "may_throw": f.may_throw(),
        "escapes": escapes_of(unit, escapes),
        "return_nullability": format!("{return_nullability:?}"),
        "returns_owned_string": returns_owned_string,
        "returned_storage": debug_text(&returned_storage.value),
        "uses_arena": uses_arena,
        "uses_arena_finalizers": uses_arena_finalizers,
        "ctor_inits_all": ctor_inits_all,
        "tail_expr_returns": tail_expr_returns,
        "inline_hint": format!("{inline_hint:?}"),
        "fp_mode": format!("{fp_mode:?}"),
        "heat": format!("{heat:?}"),
        "reach": format!("{reach:?}"),
        "inline_request": format!("{inline_request:?}"),
        "wait": format!("{wait:?}"),
        "link_symbol": link_symbol,
        "upsert_role": format!("{upsert_role:?}"),
        "intrinsic": format!("{intrinsic:?}"),
        "atomic_lowering": format!("{atomic_lowering:?}"),
        "accessor": format!("{accessor:?}"),
        "self_abi": format!("{self_abi:?}"),
        "visibility": format!("{visibility:?}"),
        "is_template_body": is_template_body,
        "expanded_size": expanded_size,
        "nonneg_locals": nonneg_locals.len(),
        "closure_env": format!("{closure_env:?}"),
        "frame_drops": format!("{frame_drops:?}"),
        "frame_array_drops": format!("{frame_array_drops:?}"),
        "machine_result_drop": format!("{machine_result_drop:?}"),
        "type_params": type_params,
        "return_type": pretty_stored_type(types, return_type),
        "effective_return_type": pretty_stored_type(types, effective_return_type),
        "throws": throws.iter().map(|t| pretty_stored_type(types, t)).collect::<Vec<_>>(),
        "params": params.len(),
        "locals": locals.len(),
    });
    // Set after the literal: more keys would take `json!` past its recursion
    // limit.
    record["receiver_retention"] = debug_text(&receiver_retention);
    record["result_alias"] = debug_text(&result_alias);
    record["returned_array_cleanup"] = debug_text(&returned_array_cleanup);
    record["unwind_owner"] = debug_text(&unwind_owner);
    record["failure_record"] = debug_text(&failure_record);
    record["call_convention"] = debug_text(&call_convention);
    record["writes_when_called"] = debug_text(&writes_when_called);
    record["trait_release_body"] = debug_text(&trait_release_body);
    record["return_pointer_claim"] = debug_text(&return_pointer_claim);
    record["result_window"] = debug_text(&result_window);
    record
}

/// A value rendered by its `Debug` form, the spelling every enum-valued fact of
/// the record carries.
fn debug_text(value: &impl Debug) -> Value {
    Value::String(format!("{value:?}"))
}

/// What the object-sharing analysis concluded about each class this program
/// defines, and the sites that concluded it.
///
/// A class the stdlib supplies is left out: its layout is fixed outside this
/// unit, so it is never a candidate and listing it would bury the program's own.
/// The sites are sorted, so the answer is the same on every run.
fn class_records(unit: &Unit) -> Vec<Value> {
    let hir = &unit.hir;
    hir.types
        .iter()
        .filter_map(|(id, def)| def.class_facts().map(|facts| (id, def, facts)))
        .filter(|(_, _, facts)| facts.origin.layout_is_mutable_here())
        .map(|(id, def, facts)| {
            let because: Vec<Value> = hir
                .ownership_proofs
                .sharing_witnesses
                .iter()
                .filter(|w| w.class == *id)
                .map(|w| {
                    json!({
                        "function": w.site.function
                            .and_then(|f| hir.try_function(f))
                            .map(|f| f.name.as_str()),
                        "node": w.site.node.map(u32::from),
                        "kind": format!("{:?}", w.site.kind),
                        "stored": hir.type_def(w.site.stored).name(),
                    })
                })
                .collect();
            json!({
                "name": def.name(),
                "sharing": facts.sharing.label(),
                "because": because,
            })
        })
        .collect()
}

/// Emit facts for every function, or just the one named by `fn_filter`, beside
/// the per-class records.
pub fn render(unit: &Unit, fn_filter: Option<&str>) -> Envelope {
    let hir = &unit.hir;
    match fn_filter {
        Some(name) => match hir.functions.iter().find(|f| f.name == name) {
            Some(f) => Envelope::pass(format!("facts of `{name}`")).with_data(
                json!({ "functions": [facts_of(unit, f)], "classes": class_records(unit) }),
            ),
            None => Envelope::new(Verdict::Empty, format!("no function `{name}`")),
        },
        None => {
            let functions: Vec<Value> = hir.functions.iter().map(|f| facts_of(unit, f)).collect();
            Envelope::pass(format!("facts of {} function(s)", functions.len()))
                .with_data(json!({ "functions": functions, "classes": class_records(unit) }))
        }
    }
}
