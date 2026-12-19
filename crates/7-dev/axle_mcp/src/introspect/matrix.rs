//! `axle_matrix` — N sources × M configurations, reporting only what differs.
//!
//! # Why a matrix and not two dumps
//!
//! Comparing two ways of writing something, or asking what a pass actually
//! bought, both end the same way today: compile twice, print two dumps, read
//! them side by side. The dumps are mostly identical and the difference is
//! three lines somewhere in the middle. Worse, the interesting axis is usually
//! *both* — "is this rewrite better, and is it better because `licm` fires?" —
//! which is a grid, not a pair.
//!
//! So the unit is a cell: one source compiled under one configuration. Each
//! cell reports a small vector of counts, and the answer is the grid plus the
//! cells that differ from the baseline. Nothing is printed that is the same
//! everywhere, which is what keeps a 4×4 grid readable.
//!
//! # The configuration axis is what answers "which pass did that"
//!
//! A configuration is an optimisation level **and** a set of transforms to run
//! without. Disabling one pass and re-reading the counts is the only way to
//! attribute an effect to it — an argument from reading the pass's source is a
//! hypothesis, this is a measurement. A name arriving as JSON is resolved
//! through `Transform::from_label` and rejected if unknown, so a typo cannot
//! masquerade as "that pass changes nothing".

use serde_json::{json, Value};

use axle_common::abi;
use axle_hir_core::verdict::BoundsCheckPolicy;

use axle_hir::expr::{HirExpr, HirExprKind, HirLValue};
use axle_hir::program::HirProgram;
use axle_hir::visitor::{walk_hir_expr, walk_hir_lvalue, HirVisit};

use super::matrix_args::{configs, sources, Config, SourceText};
use crate::compile::{self, compile_input_without};
use crate::envelope::{Envelope, Verdict};
use crate::error_model::ErrorInfo;

/// The instruction lines of a module: indented, and not a comment.
///
/// LLVM indents the body of a `define` and starts a `declare`, a type, an
/// attribute group and a metadata node at column zero, so this is the whole
/// separation between what the module *does* and what it merely names.
fn body_lines(ir: &str) -> impl Iterator<Item = &str> {
    ir.lines()
        .filter(|l| l.starts_with("  ") && !l.trim_start().starts_with(';'))
}

/// Occurrences of `needle` at the sites that execute it.
///
/// A module declares every runtime symbol it might branch to, and the
/// declaration outlives the last call site: a function whose bounds proof
/// removed every trap still carries `declare void @axle_panic_oob(i64, i64)`.
/// Counting that line reports one trap on code that has none — and since the
/// metric exists to separate "the guard is gone" from "the guard is one line
/// down", a count that can never reach zero answers neither. The same holds
/// for `@malloc` and the exception poll: the declaration names an event this
/// module may never perform.
fn at_use_sites(ir: &str, needle: &str) -> usize {
    body_lines(ir).map(|l| l.matches(needle).count()).sum()
}

/// Every symbol that hands back fresh storage, spelled from the shared table.
///
/// Counting `@malloc` alone read a *flavour* change as a *count* change, in the
/// direction that inverts the answer: `unzeroed_alloc` decides between
/// `LibcUnzeroed` and `LibcZeroed`, so running without it turned one `@malloc`
/// into one `@calloc` and the cell reported `allocations: 1 -> 0` — "disabling
/// this pass removed an allocation", the opposite of what happened. A tool
/// whose whole output is a difference cannot afford a metric that moves when
/// nothing did.
///
/// Named from [`axle_common::abi::symbol`] rather than spelled here, for the
/// reason the redirect table is: an entry the compiler renames and this file
/// does not stops being counted, silently and in the flattering direction.
/// Every allocating entry of that table is listed; `free` is not, because this
/// counts allocations.
///
/// `axle_shared_alloc` is deliberately absent: a `Shared<T>` allocation is
/// emitted as an inlined native leaf, so the body carries the allocator call
/// the leaf itself makes rather than its own name, and counting both would
/// count one allocation twice.
const ALLOCATOR_CALLS: [&str; 6] = [
    abi::symbol::MALLOC,
    abi::symbol::CALLOC,
    abi::symbol::REALLOC,
    abi::symbol::HUGE_ALLOC,
    abi::symbol::HUGE_CALLOC,
    abi::symbol::STRING_POOL_ALLOC,
];

/// Calls to any allocator, at the sites that perform them.
fn allocation_calls(ir: &str) -> usize {
    ALLOCATOR_CALLS
        .iter()
        .map(|sym| at_use_sites(ir, &format!("@{sym}(")))
        .sum()
}

/// What one cell measured: named counts, in a fixed order.
///
/// A vector rather than a struct with one field per metric, because the metrics
/// depend on the stage — an IR cell counts `trunc nsw`, a HIR cell counts
/// elided bounds checks — and a delta is then the same operation for both:
/// walk the pairs, keep what moved.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Counts {
    deltas: Vec<(&'static str, usize)>,
}

impl Counts {
    /// What the emitted LLVM says. Counts rather than text: a difference in any
    /// of these is a difference worth reading the IR for, and none of them is
    /// something a diff of two dumps would surface as a single line.
    fn of_ir(ir: &str) -> Self {
        Counts {
            deltas: vec![
                ("instructions", body_lines(ir).count()),
                ("bounds_traps", at_use_sites(ir, "axle_panic_oob")),
                ("nsw_truncs", at_use_sites(ir, " = trunc nsw ")),
                ("truncs", at_use_sites(ir, " = trunc ")),
                ("exception_polls", at_use_sites(ir, "axle_has_exception")),
                ("allocations", allocation_calls(ir)),
                // Read over the whole module, unlike the four above: a nullable box
                // is a *type*, and a `{ i1, i64 }` in a signature is one that
                // crosses the ABI whether or not this module ever builds it. The
                // others name an event, which only a call site performs.
                ("nullable_boxes", ir.matches("{ i1, i64 }").count()),
            ],
        }
    }

    /// What sema decided, before LLVM has had a chance to agree with it.
    ///
    /// This stage is what separates "the transform changed nothing" from "the
    /// transform changed something and the LLVM pipeline reached the same place
    /// anyway" — two answers that are identical in the IR and opposite in
    /// meaning. Turning a sema fold off and seeing the IR unmoved says nothing
    /// until you know whether the HIR moved.
    fn of_hir(hir: &HirProgram) -> Self {
        let mut c = HirCounts::default();
        // The program walker rather than a loop over `functions`: a lambda's
        // body lives in its own table and is emitted like any other function,
        // so a walk that skips it under-counts the HIR side against an IR side
        // that counted the same code.
        c.visit_program(hir);
        Counts {
            deltas: vec![
                ("hir_nodes", c.nodes),
                ("arithmetic", c.arithmetic),
                ("literals", c.literals),
                ("calls", c.calls),
                ("checked_indices", c.checked_indices),
                ("elided_indices", c.elided_indices),
                ("waived_indices", c.waived_indices),
                ("allocations", c.allocations),
            ],
        }
    }

    fn json(&self) -> Value {
        Value::Object(
            self.deltas
                .iter()
                .map(|(k, v)| ((*k).to_string(), json!(v)))
                .collect(),
        )
    }

    /// Only the entries that moved, as `name: from -> to`. The whole output
    /// discipline of this tool is in this function: a cell equal to the
    /// baseline contributes nothing to read.
    fn delta(&self, base: &Counts) -> Vec<String> {
        self.deltas
            .iter()
            .zip(base.deltas.iter())
            .filter(|((_, to), (_, from))| to != from)
            .map(|((name, to), (_, from))| format!("{name}: {from} -> {to}"))
            .collect()
    }
}

/// The decision-bearing shapes of a program, counted.
#[derive(Default)]
struct HirCounts {
    nodes: usize,
    arithmetic: usize,
    literals: usize,
    calls: usize,
    checked_indices: usize,
    elided_indices: usize,
    /// Accesses whose guard the **author** waived under `unsafe`, counted
    /// apart from the ones sema proved: a matrix that added them together
    /// would report an elision the compiler never made.
    waived_indices: usize,
    allocations: usize,
}

impl HirVisit for HirCounts {
    fn visit_expr(&mut self, e: &HirExpr) {
        // One `matches!` per tally rather than one `match` over the kind: a
        // counter has nothing to say about the shapes it does not count, and
        // enumerating them would state a relationship that does not exist.
        // Exhaustiveness earns its keep where a missed variant is a missed
        // *decision*, not a missed increment.
        self.nodes += 1;
        self.arithmetic += usize::from(matches!(e.kind, HirExprKind::ArithBinary(_)));
        self.calls += usize::from(matches!(e.kind, HirExprKind::Call(_)));
        self.literals += usize::from(matches!(
            e.kind,
            HirExprKind::IntLiteral(_)
                | HirExprKind::FloatLiteral(_)
                | HirExprKind::BoolLiteral(_)
                | HirExprKind::CharLiteral(_)
        ));
        // Every kind that takes storage, minus `StackAlloc` — the point:
        // `escape_promote` turns a `HeapAlloc` into one, and this counter
        // dropping is how that shows. The array-producing kinds carry an
        // `HirAllocStrategy` too, so each is an allocation, and one left out
        // hides a transform's effect.
        self.allocations += usize::from(matches!(
            e.kind,
            HirExprKind::HeapAlloc(_)
                | HirExprKind::SharedAlloc(_)
                | HirExprKind::ArenaAlloc(_)
                | HirExprKind::NewArray(_)
                | HirExprKind::ArrayRepeat { .. }
                | HirExprKind::HeapArrayInit { .. }
                | HirExprKind::ArrayConcat { .. }
        ));
        if let HirExprKind::Index(i) = &e.kind {
            self.tally_index(i.check.value);
        }
        walk_hir_expr(self, e);
    }

    /// An index in **write** position carries the same stamped policy as one in
    /// read position, and the IR-side `bounds_traps` counter cannot tell the two
    /// apart — every emitted guard is one call to the same symbol. Tallying only
    /// the read half leaves the HIR row and the IR row incomparable by exactly
    /// the number of indexed stores, with nothing to say so.
    ///
    /// Exhaustive, unlike the expression tally above: an lvalue names the few
    /// shapes a program can *address*, so enumerating them all costs one arm and
    /// buys the guarantee that a new addressable place cannot be added without
    /// this counter being made to classify it.
    fn visit_lvalue(&mut self, lvalue: &HirLValue) {
        match lvalue {
            HirLValue::Index { check, .. } => self.tally_index(check.value),
            HirLValue::Local(_)
            | HirLValue::Param(_)
            | HirLValue::Field { .. }
            | HirLValue::Deref(_)
            | HirLValue::Error => {}
        }
        walk_hir_lvalue(self, lvalue);
    }
}

impl HirCounts {
    /// File one stamped index access under the policy sema gave it. Both index
    /// positions route here so neither can be counted on terms of its own.
    fn tally_index(&mut self, check: BoundsCheckPolicy) {
        match check {
            BoundsCheckPolicy::Elided => self.elided_indices += 1,
            BoundsCheckPolicy::Waived => self.waived_indices += 1,
            BoundsCheckPolicy::Checked => self.checked_indices += 1,
        }
    }
}

/// Which stage a cell is measured at.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Stage {
    Hir,
    Llvm,
}

impl Stage {
    fn from_label(label: &str) -> Option<Self> {
        match label {
            "hir" => Some(Stage::Hir),
            "llvm" | "ir" => Some(Stage::Llvm),
            _ => None,
        }
    }
}

/// Compile every cell and report the grid plus what differs from the baseline.
pub fn render(args: &Value) -> Envelope {
    let sources = match sources(args) {
        Ok(s) => s,
        Err(m) => {
            return Envelope::new(Verdict::Fail, m.clone())
                .with_error(ErrorInfo::tool("E_BAD_INPUT", m))
        }
    };
    let configs = match configs(args) {
        Ok(c) => c,
        Err(m) => {
            return Envelope::new(Verdict::Fail, m.clone())
                .with_error(ErrorInfo::tool("E_BAD_INPUT", m))
        }
    };

    let stage_label = args.get("stage").and_then(Value::as_str).unwrap_or("llvm");
    let Some(stage) = Stage::from_label(stage_label) else {
        let m = format!("unknown stage `{stage_label}` (expected: hir | llvm)");
        return Envelope::new(Verdict::Fail, m.clone())
            .with_error(ErrorInfo::tool("E_BAD_MODE", m));
    };

    let mut cells: Vec<(String, String, Option<Counts>, Option<String>)> = Vec::new();
    for (slabel, text) in &sources {
        for cfg in &configs {
            match compile_cell(text, slabel, cfg, stage) {
                Ok(counts) => cells.push((slabel.clone(), cfg.label.clone(), Some(counts), None)),
                Err(msg) => cells.push((slabel.clone(), cfg.label.clone(), None, Some(msg))),
            }
        }
    }

    // The baseline is the first cell that compiled; every other cell is
    // reported as its delta from it, and an identical cell says "same".
    let Some(base) = cells.iter().find_map(|(_, _, c, _)| c.clone()) else {
        // Carry a real cell's failure up. A grid that reports only "no cell
        // compiled" hands back strictly less than compiling one source by hand
        // would have, and the usual cause is a single mistake shared by every
        // cell — which the first cell's own diagnostic already names.
        let first = cells
            .iter()
            .find_map(|(s, c, _, e)| e.as_ref().map(|m| format!("{s}/{c}: {m}")))
            .unwrap_or_else(|| "every cell failed to compile".to_string());
        return Envelope::new(Verdict::Fail, first.clone())
            .with_error(ErrorInfo::domain("E_ALL_CELLS_FAILED", first))
            .with_data(json!({
                "failures": cells
                    .iter()
                    .filter_map(|(s, c, _, e)| e.as_ref().map(|m| json!({
                        "source": s, "config": c, "error": m,
                    })))
                    .collect::<Vec<_>>(),
            }));
    };

    let mut differing = 0usize;
    let rows: Vec<Value> = cells
        .iter()
        .map(|(source, config, counts, err)| match (counts, err) {
            (Some(c), _) => {
                let delta = c.delta(&base);
                if !delta.is_empty() {
                    differing += 1;
                }
                json!({
                    "source": source,
                    "config": config,
                    "delta": delta,
                    "counts": c.json(),
                })
            }
            (None, e) => json!({
                "source": source,
                "config": config,
                "error": e,
            }),
        })
        .collect();

    Envelope::pass(format!(
        "{} cell(s), {differing} differing from the baseline",
        cells.len()
    ))
    .with_data(json!({
        "stage": stage_label,
        "baseline": base.json(),
        "cells": rows,
    }))
}

/// One cell: analyse with the named transforms off, then measure it at `stage`.
fn compile_cell(
    source: &SourceText,
    label: &str,
    cfg: &Config,
    stage: Stage,
) -> Result<Counts, String> {
    let unit = match source {
        SourceText::Single(text) => {
            compile::compile_once_for(text, label, &cfg.without, None, &cfg.target)
        }
        SourceText::Project(dir) => compile_input_without(
            &json!({
                "project": dir,
                "target_cpu": cfg.target.cpu,
                "target_features": cfg.target.features,
            }),
            &cfg.without,
        ),
    }
    .map_err(|f| f.summary_line())?;
    if stage == Stage::Hir {
        return Ok(Counts::of_hir(&unit.hir));
    }
    let ir = unit
        .compiler("matrix", cfg.opt)
        .compile_hir_to_ir_str(&unit.hir)
        .map_err(|errors| match errors.first() {
            Some(first) => format!("codegen failed: {first} ({} error(s))", errors.len()),
            None => "codegen failed without a diagnostic".to_string(),
        })?;
    Ok(Counts::of_ir(&ir))
}

#[cfg(test)]
mod tests {
    use axle_codegen::OptLevel;

    use super::*;
    use crate::compile::{compile_once, Target};

    /// An index the front end cannot fold: `now()` is opaque to sema, so the
    /// guard survives and the access is stamped `Checked`. A literal index into
    /// a literal array is proven at compile time and would make every assertion
    /// below hold on a program that has no bounds check at all.
    const PRELUDE: &str = "use std::sys::now;

fn main() : i32 ! IndexOutOfBoundsException {
    var a : i32[] = [1, 2, 3, 4];
    var i : i64 = now() % 3;
";

    fn count(source: &str, name: &str) -> usize {
        let unit = compile_once(source, "counter_test.axle")
            .unwrap_or_else(|f| panic!("fixture must compile: {}", f.summary_line()));
        let counts = Counts::of_hir(&unit.hir);
        counts
            .deltas
            .iter()
            .find(|(k, _)| *k == name)
            .map(|(_, v)| *v)
            .unwrap_or_else(|| panic!("no count `{name}`"))
    }

    /// A feature the target does not define is refused by codegen, and the cell
    /// reports that refusal itself: a count of errors with the text dropped
    /// leaves a typo in a matrix cell indistinguishable from any other failure.
    #[test]
    fn test_compile_cell_reports_the_codegen_refusal_text() {
        let source = SourceText::Single("fn main() : i32 { return 0; }\n".to_string());
        let cell = Config {
            label: "typo".to_string(),
            opt: OptLevel::O0,
            target: Target {
                cpu: None,
                features: Some("+avx512".to_string()),
            },
            without: Vec::new(),
        };

        let failure = compile_cell(&source, "cell.axle", &cell, Stage::Llvm)
            .expect_err("the target has no `avx512` feature");
        assert!(failure.contains("invalid --target-features"), "{failure}");
    }

    /// A second fault kind, so the cell is shown to carry the text of whichever
    /// refusal codegen made and not one fixed sentence.
    #[test]
    fn test_compile_cell_reports_an_unsigned_feature_with_its_remedy() {
        let source = SourceText::Single("fn main() : i32 { return 0; }\n".to_string());
        let cell = Config {
            label: "unsigned".to_string(),
            opt: OptLevel::O0,
            target: Target {
                cpu: None,
                features: Some("avx2".to_string()),
            },
            without: Vec::new(),
        };

        let failure = compile_cell(&source, "cell.axle", &cell, Stage::Llvm)
            .expect_err("a feature needs a sign");
        assert!(failure.contains("turned on with `+`"), "{failure}");
    }

    /// The half that was missing: an indexed **store** is an index access, and
    /// the IR-side trap counter counts its guard like any other. Counting it
    /// only in read position leaves the two stages incomparable by the number of
    /// indexed writes, with nothing in either row to say so.
    #[test]
    fn test_hir_counts_tallies_an_indexed_write() {
        let source = format!(
            "{PRELUDE}    a[i] = 9;
    return 0;
}}
"
        );
        assert_eq!(
            count(&source, "checked_indices"),
            1,
            "the store is an access"
        );
        assert_eq!(count(&source, "elided_indices"), 0);
    }

    #[test]
    fn test_hir_counts_tallies_an_indexed_read() {
        let source = format!(
            "{PRELUDE}    return a[i];
}}
"
        );
        assert_eq!(count(&source, "checked_indices"), 1);
        assert_eq!(count(&source, "elided_indices"), 0);
    }

    /// Both positions in one body, so the two tallies are shown to add rather
    /// than to shadow one another. They land in different buckets: `a`'s length
    /// is a constant, `i` is unchanged between the two, so the store's guard is
    /// the same comparison of the same two values the load would emit and
    /// `bounds_dom` elides it. The sum is what the property is about.
    #[test]
    fn test_hir_counts_tallies_a_write_and_a_read_together() {
        let source = format!(
            "{PRELUDE}    a[i] = 9;
    return a[i];
}}
"
        );
        assert_eq!(count(&source, "checked_indices"), 1);
        assert_eq!(count(&source, "elided_indices"), 1);
    }

    /// The same pair, with the index reassigned between them so no proof
    /// carries over. Without this the case above could not tell "the read was
    /// elided" from "the read was never counted" — one bucket reaching 1 is
    /// consistent with both.
    #[test]
    fn test_hir_counts_tallies_two_checked_accesses_when_no_proof_carries() {
        let source = format!(
            "{PRELUDE}    a[i] = 9;
    i = now() % 4;
    return a[i];
}}
"
        );
        assert_eq!(count(&source, "checked_indices"), 2);
        assert_eq!(count(&source, "elided_indices"), 0);
    }

    /// A read-modify-write addresses the element once, and the HIR carries one
    /// stamped policy for it — so the counter reports the access, not the two
    /// halves of the operation.
    #[test]
    fn test_hir_counts_tallies_a_compound_assignment_once() {
        let source = format!(
            "{PRELUDE}    a[i] += 9;
    return 0;
}}
"
        );
        assert_eq!(count(&source, "checked_indices"), 1);
    }

    /// The control. Without it every assertion above would also hold on a
    /// counter that incremented on any expression at all.
    #[test]
    fn test_hir_counts_report_no_index_for_a_program_without_one() {
        let source = "fn main() : i32 { return 7; }
";
        assert_eq!(count(source, "checked_indices"), 0);
        assert_eq!(count(source, "elided_indices"), 0);
    }
}
