//! One property: **a destructor tears down an enum payload exactly when the
//! final field plan proves its holder the payload's only holder.**
//!
//! # Why this is a contract
//!
//! The destructor is built before the transforms with every enum teardown it may
//! need, and `drop_insertion` solves the field plan once the transforms have run,
//! prunes the teardowns the plan does not prove and checks what is left against
//! the plan both ways. A teardown left under a copy frees storage a live name
//! reads; a proven field no destructor tears down leaks at teardown. Either is an
//! internal error the pass returns, so the property holds for a program exactly
//! when its analysis returns none.
//!
//! # What is compared
//!
//! Every `compile_pass` sample is analysed and must return no enum teardown
//! error. The floors keep the comparison from passing for nothing: the corpus
//! must keep holding owning-enum fields and keep tearing some of them down.

mod support;

use std::fs;

use axle_hir::visitor::{walk_hir_expr, HirVisit};
use axle_hir::{HirExpr, HirProgram, HirStmtKind, HirType, LocalRole, SlotFill, StorageOrigin};
use axle_hir_facts::ownership::reclaim::is_fresh_owned_alloc;

use axle_sema::{analyze_recovering, AnalyzeOptions};

/// Fewer owning-enum fields than this means the corpus stopped exercising the
/// destructor's enum teardown.
const OWNING_ENUM_FIELDS_THE_CORPUS_MUST_HOLD: usize = 2;

/// Fewer surviving teardowns than this means the plan proves nothing in the
/// corpus, and the agreement is vacuous.
const ENUM_TEARDOWNS_THE_CORPUS_MUST_KEEP: usize = 1;

/// A word of the two internal diagnostics the agreement check returns.
const ENUM_TEARDOWN_ERROR_MARK: &str = "enum payload";

/// The owning-enum fields the program's classes declare.
fn owning_enum_fields(program: &HirProgram) -> usize {
    program
        .types
        .iter()
        .flat_map(|(_, def)| def.declared_fields())
        .filter(|field| match &field.ty {
            HirType::User(held) => axle_hir::ty::is_owning_enum(&program.types, *held),
            _ => false,
        })
        .count()
}

/// The enum teardowns the program's destructors still carry.
fn surviving_teardowns(program: &HirProgram) -> usize {
    program
        .functions
        .iter()
        .filter(|f| f.kind.destructor_class().is_some())
        .map(|f| {
            let copies = f.locals_stamped(|local| local.role == LocalRole::FieldReleaseCopy);
            f.body
                .stmts
                .iter()
                .filter(|stmt| match &stmt.kind {
                    HirStmtKind::DropEnumPayload { local, .. } => copies.contains(local),
                    _ => false,
                })
                .count()
        })
        .sum()
}

#[test]
fn test_corpus_dtor_enum_teardown_equals_final_plan() {
    let meta = support::stdlib_metadata();
    let mut fields = 0;
    let mut teardowns = 0;
    let mut failures = Vec::new();
    for (relative, path) in support::collect_samples() {
        if support::expect_pass(&relative) != Some(true) {
            continue;
        }
        let source = fs::read_to_string(&path).expect("a listed sample is readable");
        let Ok(tokens) = axle_lexer::tokenize(&source) else {
            continue;
        };
        let Ok(parsed) = axle_parser::parse(tokens) else {
            continue;
        };
        let (program, errors) = analyze_recovering(&parsed, AnalyzeOptions::with_stdlib(&meta));
        failures.extend(
            errors
                .iter()
                .map(|error| error.to_string())
                .filter(|message| message.contains(ENUM_TEARDOWN_ERROR_MARK))
                .map(|message| format!("{relative}: {message}")),
        );
        fields += owning_enum_fields(&program);
        teardowns += surviving_teardowns(&program);
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    assert!(
        fields >= OWNING_ENUM_FIELDS_THE_CORPUS_MUST_HOLD,
        "only {fields} owning-enum fields: the corpus no longer exercises the agreement"
    );
    assert!(
        teardowns >= ENUM_TEARDOWNS_THE_CORPUS_MUST_KEEP,
        "only {teardowns} enum teardowns survive: the agreement is vacuous"
    );
}

/// Fewer expressions of each kind than these means the corpus no longer
/// exercises the storage projections the agreement holds them to.
const SHAPED_ALLOCATIONS_THE_CORPUS_MUST_HOLD: usize = 2000;
const FRESH_STRUCT_LITERALS_THE_CORPUS_MUST_HOLD: usize = 100;
const FRESH_BRANCHES_THE_CORPUS_MUST_HOLD: usize = 2;
const NEW_OBJECT_SLOT_FILLS_THE_CORPUS_MUST_HOLD: usize = 1500;

/// Counts and disagreements of the storage projections over one program.
#[derive(Default)]
struct StorageAgreement {
    shaped_allocations: usize,
    fresh_struct_literals: usize,
    fresh_branches: usize,
    new_object_slot_fills: usize,
    disagreements: Vec<String>,
}

impl StorageAgreement {
    fn disagree(&mut self, expr: &HirExpr, what: &str) {
        self.disagreements
            .push(format!("{what} at {:?}", expr.span));
    }
}

impl HirVisit for StorageAgreement {
    fn visit_expr(&mut self, expr: &HirExpr) {
        let fresh = is_fresh_owned_alloc(expr);
        if expr.allocation_shape().is_some() {
            self.shaped_allocations += 1;
            if !fresh {
                self.disagree(expr, "an allocation shape is not a fresh owner");
            }
        }
        if expr.is_array_allocation() && !fresh {
            self.disagree(expr, "an array allocation is not a fresh owner");
        }
        if fresh {
            match expr.peel_casts().storage_origin() {
                StorageOrigin::StructLiteral(_) => self.fresh_struct_literals += 1,
                StorageOrigin::Branch => self.fresh_branches += 1,
                StorageOrigin::Object(_)
                | StorageOrigin::ZeroedBuffer
                | StorageOrigin::ArrayLiteral(_)
                | StorageOrigin::ArrayRepeat
                | StorageOrigin::ArrayConcat
                | StorageOrigin::StringConcat
                | StorageOrigin::EnumLiteral(_) => {}
                StorageOrigin::FrameObject
                | StorageOrigin::SharedObject
                | StorageOrigin::ShareOfOwned
                | StorageOrigin::Environment
                | StorageOrigin::Call(_)
                | StorageOrigin::Awaited
                | StorageOrigin::Launch
                | StorageOrigin::TupleLiteral
                | StorageOrigin::Block(_)
                | StorageOrigin::Cast
                | StorageOrigin::Null
                | StorageOrigin::StringLiteral
                | StorageOrigin::LocalRead(_)
                | StorageOrigin::ParamRead(_)
                | StorageOrigin::OtherRead
                | StorageOrigin::NoStorage => self.disagree(
                    expr,
                    "a fresh owner whose origin holds no storage of its own",
                ),
            }
        }
        if let SlotFill::NewObject = expr.slot_fill() {
            self.new_object_slot_fills += 1;
            let made_here = matches!(
                expr.peel_transparent().storage_origin(),
                StorageOrigin::Object(_) | StorageOrigin::FrameObject | StorageOrigin::SharedObject
            );
            if !made_here {
                self.disagree(expr, "a new-object slot fill that no allocation makes");
            }
        }
        walk_hir_expr(self, expr);
    }
}

#[test]
fn test_corpus_storage_projections_agree_with_the_origin() {
    let meta = support::stdlib_metadata();
    let mut total = StorageAgreement::default();
    for (relative, path) in support::collect_samples() {
        if support::expect_pass(&relative) != Some(true) {
            continue;
        }
        let source = fs::read_to_string(&path).expect("a listed sample is readable");
        let Ok(tokens) = axle_lexer::tokenize(&source) else {
            continue;
        };
        let Ok(parsed) = axle_parser::parse(tokens) else {
            continue;
        };
        let (program, _) = analyze_recovering(&parsed, AnalyzeOptions::with_stdlib(&meta));
        for function in &program.functions {
            total.visit_function(function);
        }
    }
    assert!(
        total.disagreements.is_empty(),
        "{}",
        total.disagreements.join("\n")
    );
    assert!(
        total.shaped_allocations >= SHAPED_ALLOCATIONS_THE_CORPUS_MUST_HOLD,
        "only {} allocation shapes reached: the agreement is vacuous",
        total.shaped_allocations
    );
    assert!(
        total.fresh_struct_literals >= FRESH_STRUCT_LITERALS_THE_CORPUS_MUST_HOLD,
        "only {} fresh struct literals reached",
        total.fresh_struct_literals
    );
    assert!(
        total.fresh_branches >= FRESH_BRANCHES_THE_CORPUS_MUST_HOLD,
        "only {} fresh branches reached",
        total.fresh_branches
    );
    assert!(
        total.new_object_slot_fills >= NEW_OBJECT_SLOT_FILLS_THE_CORPUS_MUST_HOLD,
        "only {} new-object slot fills reached",
        total.new_object_slot_fills
    );
}
