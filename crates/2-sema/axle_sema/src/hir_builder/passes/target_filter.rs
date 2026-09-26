//! `@target(…)` — the port rule, at the granularity of a declaration.
//!
//! Pipeline role: the first thing that happens to a parsed program, before
//! any name is registered. A declaration whose predicate does not hold for
//! the build's [`TargetFacts`] is **removed**, so nothing downstream ever
//! sees it — not the naming table, not type checking, not codegen. That
//! ordering is the whole point: a declaration for another target is not
//! required to typecheck against this one's world, which is what lets it
//! call an API this target does not have.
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
//! The predicate is [`TargetPredicate`] — the same one `[port.<name>]`'s
//! `when` carries — and it is deliberately not a boolean algebra: a value
//! set per axis, nothing else. No `not`, no `any` / `all`, no nesting.
//! Every predicate is therefore a rectangle in the axis product space, and
//! "does this project have a target it fails to serve" stays a question
//! with an answer. A `cfg`-style expression language answers it only by
//! compiling for every target and seeing.
//!
//! The axes are closed too. A key nothing recognises would make the
//! declaration apply *nowhere* — the function silently missing, the
//! program still compiling — which is the failure Rust lived with for a
//! decade before `check-cfg`. Here it is E0757.
//!
//! # What this pass does not decide
//!
//! Whether *some* declaration of a name survives for a given target is
//! not asked here, because it is already answered where it costs nothing:
//! a call to a name no declaration provides is an ordinary undefined-name
//! error, found by compiling for that target — which `axle check --target`
//! does without a backend. Two survivors are an ordinary duplicate
//! declaration. The rule reads the same as a port's (exactly one applies)
//! and needs no new machinery to hold it.
//!
//! Entry/exit: pure over the AST — no filesystem, no ids minted. The
//! program is cloned only when a `@target` is actually present, so the
//! common case pays one scan.

use std::borrow::Cow;

use axle_ast::{
    Annotation, AnnotationArg, ClassMember, Declaration, DeclarationKind, Expression,
    ExpressionKind, Program,
};
use axle_common::target::{Arch, Platform, TargetFacts, TargetPredicate};

use crate::hir_builder::annotation::TARGET;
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

    let mut errors = Vec::new();
    let mut filtered = ast.clone();
    filtered
        .declarations
        .retain(|decl| holds(&decl.annotations, facts, &mut errors));
    for decl in &mut filtered.declarations {
        refuse_where_unread(decl, &mut errors);
        retain_members(decl, facts, &mut errors);
    }
    (Cow::Owned(filtered), errors)
}

/// Whether anything in the program carries the annotation at all.
///
/// The scan is what keeps the clone off the common path: a program with
/// no `@target` is handed on by reference.
fn mentions_target(ast: &Program) -> bool {
    ast.declarations.iter().any(|decl| {
        named_target(&decl.annotations).is_some()
            || method_annotations(decl)
                .into_iter()
                .chain(field_annotations(decl))
                .any(|a| named_target(a).is_some())
    })
}

/// The three helpers a `class` and an `exception` answer through: they declare
/// the same members, so what a `@target` does to them is one rule, written once.
fn member_method_annotations(members: &[ClassMember]) -> Vec<&[Annotation]> {
    members
        .iter()
        .filter_map(|m| match m {
            ClassMember::Method(f) => Some(f.annotations.as_slice()),
            ClassMember::Field(_) | ClassMember::Constructor(_) | ClassMember::Destructor(_) => {
                None
            }
        })
        .collect()
}

fn member_field_annotations(members: &[ClassMember]) -> Vec<&[Annotation]> {
    members
        .iter()
        .filter_map(|m| match m {
            ClassMember::Field(f) => Some(f.annotations.as_slice()),
            ClassMember::Method(_) | ClassMember::Constructor(_) | ClassMember::Destructor(_) => {
                None
            }
        })
        .collect()
}

fn retain_selected_methods(
    members: &mut Vec<ClassMember>,
    facts: &TargetFacts,
    errors: &mut Vec<SemanticError>,
) {
    members.retain(|m| match m {
        ClassMember::Method(f) => holds(&f.annotations, facts, errors),
        ClassMember::Field(_) | ClassMember::Constructor(_) | ClassMember::Destructor(_) => true,
    });
}

/// The member annotations this pass **acts** on: a method exists or does
/// not, exactly like a top-level declaration.
/// Shared with `passes::annotation_vocab`: where an `@name` may sit is one fact.
pub(crate) fn method_annotations(decl: &Declaration) -> Vec<&[Annotation]> {
    let methods: &[axle_ast::FunctionDecl] = match &decl.kind {
        // A `when` block's methods are members like any other.
        DeclarationKind::Class(c) => {
            let mut methods = member_method_annotations(&c.members);
            methods.extend(
                c.when_blocks
                    .iter()
                    .flat_map(|w| w.methods.iter().map(|f| f.annotations.as_slice())),
            );
            return methods;
        }
        DeclarationKind::Exception(e) => return member_method_annotations(&e.members),
        DeclarationKind::Struct(s) => &s.methods,
        DeclarationKind::Enum(e) => &e.methods,
        // A trait's methods carry no annotation list, and nothing else
        // has members.
        DeclarationKind::Function(_)
        | DeclarationKind::Variable(_)
        | DeclarationKind::Trait(_)
        | DeclarationKind::TypeAlias(_)
        | DeclarationKind::Use(_) => &[],
    };
    methods.iter().map(|f| f.annotations.as_slice()).collect()
}

/// The member annotations this pass **refuses**: a class whose shape
/// varies by target is a bigger question than a declaration that does or
/// does not exist, and it will be answered on purpose or not at all.
/// Shared with `passes::annotation_vocab`, like [`method_annotations`].
pub(crate) fn field_annotations(decl: &Declaration) -> Vec<&[Annotation]> {
    match &decl.kind {
        DeclarationKind::Class(c) => member_field_annotations(&c.members),
        DeclarationKind::Exception(e) => member_field_annotations(&e.members),
        DeclarationKind::Struct(s) => s.fields.iter().map(|f| f.annotations.as_slice()).collect(),
        DeclarationKind::Function(_)
        | DeclarationKind::Variable(_)
        | DeclarationKind::Trait(_)
        | DeclarationKind::Enum(_)
        | DeclarationKind::TypeAlias(_)
        | DeclarationKind::Use(_) => Vec::new(),
    }
}

/// Refuse a `@target` where this pass does not act.
///
/// An annotation nobody reads is the failure this whole mechanism exists
/// to avoid: a condition that looks like it decides something and
/// decides nothing.
fn refuse_where_unread(decl: &Declaration, errors: &mut Vec<SemanticError>) {
    for annotations in field_annotations(decl) {
        if let Some(annotation) = named_target(annotations) {
            errors.push(SemanticError::target_not_read_here(
                "a field",
                annotation.span,
            ));
        }
    }
}

/// Drop the methods this target does not select.
///
/// A free function's annotations sit on its [`Declaration`] *and* on its
/// [`FunctionDecl`](axle_ast::FunctionDecl); a method has only the
/// latter, which is why members are filtered here and top-level
/// declarations above. Reading both for a free function would report one
/// malformed predicate twice.
fn retain_members(decl: &mut Declaration, facts: &TargetFacts, errors: &mut Vec<SemanticError>) {
    match &mut decl.kind {
        DeclarationKind::Class(c) => retain_selected_methods(&mut c.members, facts, errors),
        DeclarationKind::Exception(e) => retain_selected_methods(&mut e.members, facts, errors),
        DeclarationKind::Struct(s) => s.methods.retain(|f| holds(&f.annotations, facts, errors)),
        DeclarationKind::Enum(e) => e.methods.retain(|f| holds(&f.annotations, facts, errors)),
        DeclarationKind::Function(_)
        | DeclarationKind::Variable(_)
        | DeclarationKind::Trait(_)
        | DeclarationKind::TypeAlias(_)
        | DeclarationKind::Use(_) => {}
    }
}

/// Whether these annotations select `facts` — `true` when none of them is
/// a `@target`, since an unannotated declaration applies everywhere.
fn holds(annotations: &[Annotation], facts: &TargetFacts, errors: &mut Vec<SemanticError>) -> bool {
    let Some(annotation) = named_target(annotations) else {
        return true;
    };
    match predicate_of(annotation, errors) {
        Some(predicate) => predicate.holds(facts),
        // A malformed predicate reports itself and keeps the code it sits
        // on: one bad annotation should not also erase a declaration.
        None => true,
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
            "os" => predicate.os = Some(axis_values(OS, value, span, errors)?),
            "arch" => predicate.arch = Some(axis_values(ARCH, value, span, errors)?),
            "feature" => {
                let named = names_in(value).unwrap_or_default();
                let first = named.first().map(String::as_str).unwrap_or("…");
                errors.push(SemanticError::target_feature_unsupported(first, span));
                return None;
            }
            other => {
                errors.push(SemanticError::target_unknown_axis(other, "os, arch", span));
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
    key: "os",
    parse: Platform::parse,
    valid: Platform::names,
};

const ARCH: Axis<Arch> = Axis {
    key: "arch",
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
    use axle_common::target::{Arch, Platform};

    use super::*;
    use crate::error::ErrorCode;

    fn parse(source: &str) -> Program {
        let tokens = axle_lexer::tokenize(source).expect("lex");
        axle_parser::parse(tokens).expect("parse")
    }

    fn facts(os: Platform) -> TargetFacts {
        TargetFacts::new(os, Arch::X86_64)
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

        let (x86, _) = apply(&ast, &TargetFacts::new(Platform::Linux, Arch::X86_64));
        assert!(names(&x86).is_empty(), "right os, wrong arch");

        let (arm, _) = apply(&ast, &TargetFacts::new(Platform::Linux, Arch::Aarch64));
        assert_eq!(names(&arm), vec!["f"]);
    }

    /// An annotation nobody reads is the failure the closed axes exist to
    /// prevent, so a `@target` the pass does not act on is refused rather
    /// than ignored.
    #[test]
    fn test_apply_refuses_a_target_on_a_field() {
        let ast = parse(
            "class Window {
                 @target(os = windows)
                 hwnd : i64;
                 constructor() { self.hwnd = 0; }
             }
             fn main() : i32 { return 0; }
",
        );
        let (_, errors) = apply(&ast, &facts(Platform::Windows));
        assert_eq!(errors.len(), 1);
        assert_eq!(errors[0].code, ErrorCode::E0757);
    }

    /// A struct's methods are filtered like a class's. They were not,
    /// once: the scan that decides whether to filter at all did not look
    /// at them, so the annotation was read by nobody and the method
    /// compiled on every target.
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
}
