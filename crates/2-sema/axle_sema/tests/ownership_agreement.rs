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

use axle_hir::{HirProgram, HirStmtKind, HirType, LocalRole};

use axle_sema::{analyze_recovering, AnalyzeOptions, ErrorCode};

/// Fewer owning-enum fields than this means the corpus stopped exercising the
/// destructor's enum teardown.
const OWNING_ENUM_FIELDS_THE_CORPUS_MUST_HOLD: usize = 2;

/// Fewer surviving teardowns than this means the plan proves nothing in the
/// corpus, and the agreement is vacuous.
const ENUM_TEARDOWNS_THE_CORPUS_MUST_KEEP: usize = 1;

/// A word of the two internal diagnostics the agreement check returns. They
/// share E0001 with every internal error and no variant tells them apart, so
/// the code narrows and the wording picks.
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
                .filter(|error| error.code == ErrorCode::E0001)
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
