//! `@target(…)` — the port rule, at the granularity of a declaration.
//!
//! Pipeline role: the first thing that happens to a parsed program, before any
//! name is registered. A declaration whose predicate does not hold for the build's
//! [`TargetFacts`] is **removed**, so nothing downstream ever sees it — not the
//! naming table, not type checking, not codegen. That ordering is the whole point:
//! a declaration for another target is not required to typecheck against this
//! one's world, which is what lets it call an API this target does not have.
//!
//! ```axle
//! @target(os = windows)
//! fn pageSize() : i32 { return systemInfo().dwPageSize as i32; }
//!
//! @target(os = linux)
//! fn pageSize() : i32 { return sysconf(SC_PAGESIZE); }
//! ```
//!
//! # Why this grammar and no other
//!
//! The predicate is [`TargetPredicate`] — the same one `[port.<name>]`'s `when`
//! carries — and it is deliberately not a boolean algebra: a value set per axis,
//! nothing else. No `not`, no `any` / `all`, no nesting. Every predicate is
//! therefore a rectangle in the axis product space, and "does this project have a
//! target it fails to serve" stays a question with an answer; a `cfg`-style
//! expression language answers it only by compiling for every target and seeing.
//! The axes are closed too: a key nothing recognises would make the declaration
//! apply *nowhere* — the function silently missing, the program still compiling —
//! so it is E0757.
//!
//! # What this pass does not decide
//!
//! Whether *some* declaration of a name survives for a given target is not asked
//! here, because it is already answered where it costs nothing: a call to a name no
//! declaration provides is an ordinary undefined-name error, found by compiling for
//! that target — which `axle check --target` does without a backend. Two survivors
//! are an ordinary duplicate declaration.
//!
//! Entry/exit: pure over the AST — no filesystem, no ids minted. The program is
//! cloned only when a `@target` is actually present, so the common case pays one
//! scan.

use std::borrow::Cow;

use axle_common::target::{axis, Arch, Platform, TargetFacts, TargetPredicate};

use axle_ast::declaration::{Annotation, AnnotationArg, ClassMember, Declaration, DeclarationKind};
use axle_ast::expression::{Expression, ExpressionKind};
use axle_ast::program::Program;

use crate::hir_builder::annotation::{methods, TARGET};
use crate::SemanticError;

/// Drop every declaration `facts` does not select.
///
/// Returns the program to lower — borrowed unchanged when nothing in it
/// is annotated — and the diagnostics for predicates that could not be
/// read. A malformed predicate does not filter: the declaration stays, so
/// one bad annotation reports itself instead of also erasing the code it
/// sits on.
pub(crate) fn apply<'a>(
    ast: &'a Program,
    facts: &TargetFacts,
) -> (Cow<'a, Program>, Vec<SemanticError>) {
    if !mentions_target(ast) {
        return (Cow::Borrowed(ast), Vec::new());
    }

    let mut selection = Selection::new(facts);
    let mut filtered = ast.clone();
    filtered
        .declarations
        .retain(|decl| selection.holds(&decl.annotations));
    for decl in &mut filtered.declarations {
        retain_members(decl, &mut selection);
    }
    SemanticError::drop_repeats(&mut selection.errors, 0);
    (Cow::Owned(filtered), selection.errors)
}

/// One selection run: the target and the diagnostics so far.
///
/// A member of an `extern` block carries the block's annotations ahead of its
/// own, so one malformed `@target` is met once per member; [`SemanticError::drop_repeats`]
/// makes those meetings one diagnostic.
struct Selection<'f> {
    facts: &'f TargetFacts,
    errors: Vec<SemanticError>,
}

impl<'f> Selection<'f> {
    fn new(facts: &'f TargetFacts) -> Self {
        Self {
            facts,
            errors: Vec::new(),
        }
    }

    /// Whether these annotations select the target — every `@target` among
    /// them holds, and `true` when there is none, since an unannotated
    /// declaration applies everywhere. Every one, because a member of an
    /// `extern` block carries the block's predicate ahead of its own: the
    /// member is selected where both are. Anywhere else a second `@target` is
    /// refused by `annotation_check`, which vets the block's layer apart.
    fn holds(&mut self, annotations: &[Annotation]) -> bool {
        annotations
            .iter()
            .filter(|a| a.name == TARGET)
            .all(
                |annotation| match predicate_of(annotation, &mut self.errors) {
                    Some(predicate) => predicate.holds(self.facts),
                    // A malformed predicate reports itself and keeps the code it
                    // sits on: one bad annotation should not also erase a
                    // declaration.
                    None => true,
                },
            )
    }
}

/// Whether any declaration or method carries the annotation — the only
/// sites it is read on.
///
/// The scan is what keeps the clone off the common path: a program with
/// no `@target` is handed on by reference.
fn mentions_target(ast: &Program) -> bool {
    ast.declarations.iter().any(|decl| {
        named_target(&decl.annotations).is_some()
            || methods(decl)
                .into_iter()
                .any(|method| named_target(&method.decl.annotations).is_some())
    })
}

/// A class's or an exception's members: a method is selected like a
/// declaration, while a field, the constructor and the destructor stay with
/// the type.
fn retain_selected_methods(members: &mut Vec<ClassMember>, selection: &mut Selection<'_>) {
    members.retain(|m| match m {
        ClassMember::Method(f) => selection.holds(&f.annotations),
        ClassMember::Field(_) | ClassMember::Constructor(_) | ClassMember::Destructor(_) => true,
    });
}

/// Drop the methods this target does not select.
///
/// A free function's annotations sit on its [`Declaration`] *and* on its
/// [`FunctionDecl`](axle_ast::declaration::FunctionDecl); a method has only the
/// latter, which is why members are filtered here and top-level
/// declarations above. Reading both for a free function would report one
/// malformed predicate twice.
fn retain_members(decl: &mut Declaration, selection: &mut Selection<'_>) {
    match &mut decl.kind {
        DeclarationKind::Class(c) => {
            retain_selected_methods(&mut c.members, selection);
            for block in &mut c.when_blocks {
                block.methods.retain(|f| selection.holds(&f.annotations));
            }
        }
        DeclarationKind::Exception(e) => retain_selected_methods(&mut e.members, selection),
        DeclarationKind::Struct(s) => s.methods.retain(|f| selection.holds(&f.annotations)),
        DeclarationKind::Enum(e) => e.methods.retain(|f| selection.holds(&f.annotations)),
        DeclarationKind::Function(_)
        | DeclarationKind::Variable(_)
        | DeclarationKind::Trait(_)
        | DeclarationKind::Impl(_)
        | DeclarationKind::TypeAlias(_)
        | DeclarationKind::Use(_) => {}
    }
}

fn named_target(annotations: &[Annotation]) -> Option<&Annotation> {
    annotations.iter().find(|a| a.name == TARGET)
}

/// Read `@target(os = linux, arch = [x86_64, aarch64])` into a predicate.
///
/// `None` when it could not be read, with the reason already in `errors`
/// — the pass accumulates diagnostics rather than returning them, so one
/// annotation's mistake does not stop the ones after it from being seen.
fn predicate_of(
    annotation: &Annotation,
    errors: &mut Vec<SemanticError>,
) -> Option<TargetPredicate> {
    let span = annotation.span;
    let mut predicate = TargetPredicate::any();
    for arg in &annotation.args {
        let AnnotationArg::Named { name, value } = arg else {
            errors.push(SemanticError::target_arg_must_be_named(span));
            return None;
        };
        match name.as_str() {
            axis::OS => predicate.os = Some(axis_values(OS, value, span, errors)?),
            axis::ARCH => predicate.arch = Some(axis_values(ARCH, value, span, errors)?),
            axis::FEATURE => {
                let named = names_in(value).unwrap_or_default();
                let first = named.first().map(String::as_str).unwrap_or("…");
                errors.push(SemanticError::target_feature_unsupported(first, span));
                return None;
            }
            other => {
                errors.push(SemanticError::target_unknown_axis(
                    other,
                    &[OS.key, ARCH.key].join(", "),
                    span,
                ));
                return None;
            }
        }
    }
    Some(predicate)
}

/// One axis: its key, how a word becomes a value, and the spellings a
/// refusal lists. The three always travel together, so they are one
/// argument rather than three positional ones.
struct Axis<T: 'static> {
    key: &'static str,
    parse: fn(&str) -> Option<T>,
    valid: fn() -> Vec<&'static str>,
}

const OS: Axis<Platform> = Axis {
    key: axis::OS,
    parse: Platform::parse,
    valid: Platform::names,
};

const ARCH: Axis<Arch> = Axis {
    key: axis::ARCH,
    parse: Arch::parse,
    valid: Arch::names,
};

/// One axis. values, however they were written: a bare name, a string, or
/// a list of either — the same three spellings `axle.toml` accepts, so a
/// predicate reads the same in both places.
fn axis_values<T>(
    axis: Axis<T>,
    value: &Expression,
    span: axle_ast::Span,
    errors: &mut Vec<SemanticError>,
) -> Option<Vec<T>> {
    let Some(written) = names_in(value) else {
        errors.push(SemanticError::target_value_not_a_name(axis.key, span));
        return None;
    };
    let mut values = Vec::with_capacity(written.len());
    for word in written {
        match (axis.parse)(&word) {
            Some(v) => values.push(v),
            None => {
                errors.push(SemanticError::target_unknown_value(
                    axis.key,
                    &word,
                    &(axis.valid)().join(", "),
                    span,
                ));
                return None;
            }
        }
    }
    Some(values)
}

/// The names an expression spells, or `None` when it spells none.
fn names_in(value: &Expression) -> Option<Vec<String>> {
    match &value.kind {
        ExpressionKind::Identifier(name) => Some(vec![name.clone()]),
        ExpressionKind::StringLiteral(text) => Some(vec![text.clone()]),
        ExpressionKind::ArrayInit(elements) => {
            let mut out = Vec::with_capacity(elements.len());
            for element in elements {
                out.extend(names_in(element)?);
            }
            Some(out)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use axle_common::target::{Arch, Platform, Target};

    use super::*;
    use crate::error::ErrorCode;

    fn parse(source: &str) -> Program {
        let tokens = axle_lexer::tokenize(source).expect("lex");
        axle_parser::parse(tokens).expect("parse")
    }

    fn facts(os: Platform) -> TargetFacts {
        TargetFacts::from(Target {
            os,
            arch: Arch::X86_64,
        })
    }

    fn names(program: &Program) -> Vec<String> {
        program
            .declarations
            .iter()
            .filter_map(|d| match &d.kind {
                DeclarationKind::Function(f) => Some(f.name.clone()),
                DeclarationKind::Class(c) => Some(c.name.clone()),
                _ => None,
            })
            .collect()
    }

    /// The rule, in one assertion: the same source is two programs, and
    /// which one is decided by the target and nothing else.
    #[test]
    fn test_apply_keeps_the_declaration_this_target_selects() {
        let ast = parse(
            "@target(os = windows)\nfn pick() : i32 { return 1; }\n\
             @target(os = linux)\nfn pick() : i32 { return 2; }\n",
        );

        let (win, errors) = apply(&ast, &facts(Platform::Windows));
        assert!(errors.is_empty());
        assert_eq!(names(&win), vec!["pick"], "one survives, not two");
        assert!(win.declarations.iter().any(|d| matches!(
            &d.kind,
            DeclarationKind::Function(f) if f.name == "pick"
        )));

        let (lin, _) = apply(&ast, &facts(Platform::Linux));
        assert_eq!(names(&lin), vec!["pick"]);
    }

    #[test]
    fn test_apply_drops_the_declaration_no_target_axis_matches() {
        let ast = parse("@target(os = linux)\nfn onlyLinux() : i32 { return 1; }\n");
        let (win, errors) = apply(&ast, &facts(Platform::Windows));
        assert!(errors.is_empty());
        assert!(names(&win).is_empty(), "nothing survives for windows");
    }

    /// An unannotated declaration applies everywhere, and a program with
    /// no annotation at all is handed on **borrowed** — the clone is what
    /// the scan exists to avoid.
    #[test]
    fn test_apply_borrows_a_program_that_names_no_target() {
        let ast = parse("fn plain() : i32 { return 1; }\n");
        let (out, errors) = apply(&ast, &facts(Platform::Linux));
        assert!(errors.is_empty());
        assert!(
            matches!(out, Cow::Borrowed(_)),
            "no clone without a `@target`"
        );
        assert_eq!(names(&out), vec!["plain"]);
    }

    #[test]
    fn test_apply_filters_a_class_method_by_its_own_target() {
        let ast = parse(
            "class Window {\n\
             \x20   constructor() {}\n\
             \x20   @target(os = windows)\n\
             \x20   fn setDarkTitleBar(self, on : bool) : void {}\n\
             \x20   fn show(self) : void {}\n\
             }\n",
        );

        let count = |facts: &TargetFacts| {
            let (out, errors) = apply(&ast, facts);
            assert!(errors.is_empty());
            out.declarations
                .iter()
                .filter_map(|d| match &d.kind {
                    DeclarationKind::Class(c) => Some(c.members.len()),
                    _ => None,
                })
                .sum::<usize>()
        };

        assert_eq!(
            count(&facts(Platform::Windows)),
            3,
            "constructor + two methods"
        );
        assert_eq!(
            count(&facts(Platform::Linux)),
            2,
            "the windows-only method is gone"
        );
    }

    /// A value the axis does not have is refused rather than read as
    /// "never": a declaration that applies nowhere would leave the
    /// program compiling with a function silently missing.
    #[test]
    fn test_apply_refuses_a_value_the_axis_does_not_have() {
        let ast = parse("@target(os = linex)\nfn f() : i32 { return 1; }\n");
        let (out, errors) = apply(&ast, &facts(Platform::Linux));
        assert_eq!(errors.len(), 1);
        assert_eq!(errors[0].code, ErrorCode::E0757);
        assert_eq!(
            names(&out),
            vec!["f"],
            "a malformed predicate reports itself and keeps the code it sits on"
        );
    }

    #[test]
    fn test_apply_refuses_an_axis_the_compiler_has_no_name_for() {
        let ast = parse("@target(platform = linux)\nfn f() : i32 { return 1; }\n");
        let (_, errors) = apply(&ast, &facts(Platform::Linux));
        assert_eq!(errors.len(), 1);
        assert_eq!(errors[0].code, ErrorCode::E0757);
    }

    /// A feature cannot be checked against the manifest that declares it,
    /// so gating on one is refused rather than silently never matching.
    #[test]
    fn test_apply_refuses_a_feature_gate() {
        let ast = parse("@target(feature = wayland)\nfn f() : i32 { return 1; }\n");
        let (_, errors) = apply(&ast, &facts(Platform::Linux));
        assert_eq!(errors.len(), 1);
        assert_eq!(errors[0].code, ErrorCode::E0757);
    }

    #[test]
    fn test_apply_refuses_a_positional_argument() {
        let ast = parse("@target(linux)\nfn f() : i32 { return 1; }\n");
        let (_, errors) = apply(&ast, &facts(Platform::Linux));
        assert_eq!(errors.len(), 1);
    }

    /// Both list spellings the manifest accepts work here too, so a
    /// predicate reads the same in `axle.toml` and in a source file.
    #[test]
    fn test_apply_reads_a_list_and_a_string_the_way_a_manifest_does() {
        let ast = parse(
            "@target(os = [windows, macos])\nfn a() : i32 { return 1; }\n\
             @target(os = \"linux\")\nfn b() : i32 { return 2; }\n",
        );

        let (mac, errors) = apply(&ast, &facts(Platform::MacOs));
        assert!(errors.is_empty());
        assert_eq!(names(&mac), vec!["a"]);

        let (lin, _) = apply(&ast, &facts(Platform::Linux));
        assert_eq!(names(&lin), vec!["b"]);
    }

    /// Two axes narrow together: the declaration applies only where both
    /// hold, which is set intersection and not a second rule.
    #[test]
    fn test_apply_requires_every_axis_of_the_predicate() {
        let ast = parse("@target(os = linux, arch = aarch64)\nfn f() : i32 { return 1; }\n");

        let (x86, _) = apply(
            &ast,
            &TargetFacts::from(Target {
                os: Platform::Linux,
                arch: Arch::X86_64,
            }),
        );
        assert!(names(&x86).is_empty(), "right os, wrong arch");

        let (arm, _) = apply(
            &ast,
            &TargetFacts::from(Target {
                os: Platform::Linux,
                arch: Arch::Aarch64,
            }),
        );
        assert_eq!(names(&arm), vec!["f"]);
    }

    /// A struct's methods are filtered like a class's: the scan that decides
    /// whether to filter at all must see them, or the annotation is read by
    /// nobody and the method compiles on every target.
    #[test]
    fn test_apply_filters_a_struct_method_by_its_own_target() {
        let ast = parse(
            "struct S {\n\
             @target(os = windows)\n    fn pick(self) : i32 { return 1; }\n\
             @target(os = linux)\n    fn pick(self) : i32 { return 2; }\n\
             }\n",
        );

        let (win, errors) = apply(&ast, &facts(Platform::Windows));
        assert!(errors.is_empty());
        let kept = win
            .declarations
            .iter()
            .find_map(|d| match &d.kind {
                DeclarationKind::Struct(s) => Some(s.methods.len()),
                _ => None,
            })
            .expect("the struct survives");
        assert_eq!(kept, 1, "one method survives, not two");
    }

    /// A `when` block's methods are members too: a `@target` on one filters
    /// it, as on any other method.
    #[test]
    fn test_apply_filters_a_when_block_method_by_its_own_target() {
        let ast = parse(
            "class Box<T> {\n\
             \x20   constructor() {}\n\
             \x20   when T is Ord {\n\
             \x20     @target(os = windows)\n      fn pick(self) : i32 { return 1; }\n\
             \x20     @target(os = linux)\n      fn pick(self) : i32 { return 2; }\n\
             \x20   }\n\
             }\n",
        );

        let (win, errors) = apply(&ast, &facts(Platform::Windows));
        assert!(errors.is_empty());
        let kept = win
            .declarations
            .iter()
            .find_map(|d| match &d.kind {
                DeclarationKind::Class(c) => Some(c.when_blocks[0].methods.len()),
                _ => None,
            })
            .expect("the class survives");
        assert_eq!(kept, 1, "one method survives, not two");
    }

    /// A block's `@target` selects every member of it: a block selected away
    /// leaves none of its declarations behind, a block with no `@target`
    /// keeps its own everywhere.
    #[test]
    fn test_apply_drops_every_member_of_a_block_selected_away() {
        let program = parse(
            "@target(os = windows) extern \"C\" from \"winmm\" { fn timeBeginPeriod(ms : i32) : i32; }
             @target(os = linux) extern \"C\" from \"m\" { fn fabs(v : f64) : f64; }
             extern \"C\" from \"z\" { fn crc() : i32; }
             fn main() : i32 { return 0; }",
        );
        let (linux, errors) = apply(&program, &facts(Platform::Linux));
        assert!(errors.is_empty());
        assert_eq!(
            names(&linux),
            vec!["fabs".to_string(), "crc".to_string(), "main".to_string()]
        );
    }

    /// The block's predicate is copied onto every member, and a malformed one
    /// is one mistake, reported once.
    #[test]
    fn test_apply_reports_a_malformed_block_target_once() {
        let program = parse(
            "@target(os = linex) extern \"C\" from \"k\" {
                 fn first() : i32;
                 fn second() : i32;
             }
             fn main() : i32 { return 0; }",
        );
        let (kept, errors) = apply(&program, &facts(Platform::Linux));
        assert_eq!(errors.len(), 1, "one annotation, one diagnostic");
        assert_eq!(errors[0].code, ErrorCode::E0757);
        assert_eq!(
            names(&kept).len(),
            3,
            "a malformed predicate keeps the members it sits on"
        );
    }

    /// A member's own `@target` narrows its block's: it is selected where both
    /// hold, and nowhere else.
    #[test]
    fn test_apply_selects_a_block_member_where_both_predicates_hold() {
        let program = parse(
            "@target(os = windows) extern \"C\" from \"k\" {
                 @target(os = linux) fn nowhere() : i32;
                 fn onWindows() : i32;
             }
             fn main() : i32 { return 0; }",
        );
        let (windows, _) = apply(&program, &facts(Platform::Windows));
        let (linux, _) = apply(&program, &facts(Platform::Linux));
        assert_eq!(
            names(&windows),
            vec!["onWindows".to_string(), "main".to_string()]
        );
        assert_eq!(names(&linux), vec!["main".to_string()]);
    }
}
