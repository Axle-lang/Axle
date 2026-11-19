//! **Invariant**: no count operation sema hands codegen names a parameter
//! stamped `Borrows`.
//!
//! Whether a parameter's co-ownership pair is net zero is decided once, by
//! `param_rc_convention`'s proof and `refcount_balance`'s elision. Codegen
//! transcribes every `RefcountInc` / `RefcountDec` it receives, so a count
//! operation over a `Borrows` parameter would bump or drop a count the caller
//! never lent: a leak on an inc, a use-after-free on a dec.
//!
//! The sweep carries two floors, so a corpus that holds no `Borrows` parameter
//! or no count operation on a parameter cannot pass it vacuously.

mod support;

use std::fs;

use axle_hir::stdlib_metadata::StdlibMetadata;
use axle_hir::visitor::{walk_hir_expr, HirVisit};
use axle_hir::{HirExpr, HirExprKind, HirFunction, HirProgram, ParamId, ParamRcConvention};

use axle_sema::{analyze_with_opts, AnalyzeOptions};

fn lowered(source: &str, meta: &StdlibMetadata) -> Option<HirProgram> {
    let tokens = axle_lexer::tokenize(source).ok()?;
    let program = axle_parser::parse(tokens).ok()?;
    analyze_with_opts(&program, AnalyzeOptions::with_stdlib(meta)).ok()
}

/// The bare parameters the count operations of one body name.
#[derive(Default)]
struct CountedParams {
    params: Vec<ParamId>,
}

impl HirVisit for CountedParams {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::RefcountInc { inner, .. } | HirExprKind::RefcountDec { inner, .. } =
            &expr.kind
        {
            if let HirExprKind::Param(id) = &inner.kind {
                self.params.push(*id);
            }
        }
        walk_hir_expr(self, expr);
    }
}

fn borrows(f: &HirFunction, id: ParamId) -> bool {
    f.params
        .iter()
        .any(|p| p.id == id && p.rc_convention == ParamRcConvention::Borrows)
}

#[test]
fn test_no_count_operation_names_a_borrows_parameter() {
    let meta = support::stdlib_metadata();
    let mut borrows_params = 0;
    let mut counted_params = 0;
    let mut disagreements = Vec::new();
    for (name, path) in support::collect_samples() {
        if support::expect_pass(&name) != Some(true) {
            continue;
        }
        let Some(program) = fs::read_to_string(&path)
            .ok()
            .and_then(|source| lowered(&source, &meta))
        else {
            continue;
        };
        for f in &program.functions {
            borrows_params += f
                .params
                .iter()
                .filter(|p| p.rc_convention == ParamRcConvention::Borrows)
                .count();
            let mut counted = CountedParams::default();
            counted.visit_block(&f.body);
            counted_params += counted.params.len();
            for id in counted.params.into_iter().filter(|id| borrows(f, *id)) {
                disagreements.push(format!("  {name}: `{}` param#{}", f.name, id.0));
            }
        }
    }
    assert!(
        borrows_params > 0 && counted_params > 0,
        "the corpus holds {borrows_params} `Borrows` parameters and {counted_params} count \
         operations on a parameter; with either at zero this sweep compares nothing"
    );
    assert!(
        disagreements.is_empty(),
        "a count operation names a `Borrows` parameter, which codegen would transcribe:\n{}",
        disagreements.join("\n")
    );
}
