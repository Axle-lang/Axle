//! Every `@<name>(…)` in the program, held to its spec: the one place an
//! annotation is judged against its own table. A contradiction between an
//! annotation and a keyword (`inline fn` beside `@heat(cold)`) is raised where
//! the function is built, the one place both are read.
//!
//! Pipeline role: runs on the unfiltered AST before any name is registered
//! (`hir_builder::api::vet_and_select`). The table and its rationale live in
//! `hir_builder::annotation`; this is the walk over every site an `@<name>` may
//! sit on — each declaration as its own [`Site`], every method, every field,
//! enumerated as `target_filter` enumerates them (`annotation::members`). What
//! it refuses, no lowering reads: they resolve through the same engine.
//!
//! Sites with no annotation list (constructor, destructor, `when` header, trait
//! member) are refused by the parser, so none reaches this walk unchecked.

use axle_ast::{Declaration, DeclarationKind, Program};

use crate::hir_builder::annotation::{self, field_annotations, method_annotations, Site};
use crate::SemanticError;

/// Every refusal the annotations in `ast` earn, in source order.
pub(crate) fn check(ast: &Program) -> Vec<SemanticError> {
    let mut errors = Vec::new();
    for decl in &ast.declarations {
        errors.extend(check_declaration(decl));
        for methods in method_annotations(decl) {
            errors.extend(annotation::check(methods, Site::Method));
        }
        for fields in field_annotations(decl) {
            errors.extend(annotation::check(fields, Site::Field));
        }
    }
    annotation::dedup_repeated(&mut errors);
    errors
}

/// The refusals a declaration's own annotation list earns — split in two for
/// a block member, which carries the block's annotations ahead of its own
/// (`ExternBlockOrigin::block_annotation_count` says how many). The two layers
/// are two sites, so a member's `@target` beside the block's is a narrowing and
/// not one annotation written twice; the block layer is met once per member and
/// reported once by [`annotation::dedup_repeated`].
fn check_declaration(decl: &Declaration) -> Vec<SemanticError> {
    let block_layer = match &decl.kind {
        DeclarationKind::Function(f) => f
            .extern_from
            .as_ref()
            .map_or(0, |origin| origin.block_annotation_count),
        DeclarationKind::Variable(_)
        | DeclarationKind::Struct(_)
        | DeclarationKind::Class(_)
        | DeclarationKind::Exception(_)
        | DeclarationKind::Trait(_)
        | DeclarationKind::Enum(_)
        | DeclarationKind::TypeAlias(_)
        | DeclarationKind::Use(_) => 0,
    };
    let (block, own) = decl
        .annotations
        .split_at(block_layer.min(decl.annotations.len()));
    let mut errors = annotation::check(block, Site::ExternBlock);
    errors.extend(annotation::check(own, Site::of(decl)));
    errors
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::ErrorCode;

    fn parse(source: &str) -> Program {
        let tokens = axle_lexer::tokenize(source).expect("lex");
        axle_parser::parse(tokens).expect("parse")
    }

    #[test]
    fn test_check_refuses_an_unknown_top_level_annotation() {
        let ast = parse("@fastmath\nfn f() : i32 { return 1; }\n");
        let errors = check(&ast);
        assert_eq!(errors.len(), 1);
        assert_eq!(errors[0].code, ErrorCode::E0011);
        assert!(errors[0].message.contains("fastmath"));
    }

    #[test]
    fn test_check_refuses_an_unknown_field_annotation() {
        let ast = parse(
            "class Point {\n\
             \x20   @packd\n    x : i32,\n\
             \x20   constructor(x : i32) { self.x = x; }\n\
             }\n",
        );
        let errors = check(&ast);
        assert_eq!(errors.len(), 1);
        assert_eq!(errors[0].code, ErrorCode::E0011);
    }

    #[test]
    fn test_check_refuses_an_unknown_when_block_method_annotation() {
        let ast = parse(
            "class Vec<T> {\n\
             \x20   constructor() {}\n\
             \x20   when T: Ord {\n\
             \x20     @fastt\n      fn sort() { return; }\n\
             \x20   }\n\
             }\n",
        );
        let errors = check(&ast);
        assert_eq!(errors.len(), 1);
        assert_eq!(errors[0].code, ErrorCode::E0011);
    }

    #[test]
    fn test_check_refuses_an_unknown_method_annotation() {
        let ast = parse(
            "class C {\n\
             \x20   constructor() {}\n\
             \x20   @strictt\n    fn m(self) : i32 { return 1; }\n\
             }\n",
        );
        let errors = check(&ast);
        assert_eq!(errors.len(), 1);
        assert_eq!(errors[0].code, ErrorCode::E0011);
    }

    /// `@derive` included, though the parser has already spent it.
    #[test]
    fn test_check_accepts_every_known_annotation() {
        let ast = parse(
            "@derive(Eq)\nclass Point { x : i32, constructor(x : i32) { self.x = x; } }\n\
             @float(fast)\nfn a() : f64 { return 1.0; }\n\
             @heat(cold)\nfn b() : f64 { return 1.0; }\n\
             @target(os = linux)\nfn c() : i32 { return 1; }\n\
             class Map { constructor() {} @upsert(\"lookup\") fn d(self, k : i32) : i32 { return k; } }\n\
             @link(symbol = \"getpid\")\nextern \"C\" fn e() : i32;\n\
             @layout(packed)\nextern \"C\" class Raw { x : i32, constructor(x : i32) { self.x = x; } }\n",
        );
        assert!(check(&ast).is_empty());
    }

    /// The hint must come from the suggestion, not the vocabulary list.
    #[test]
    fn test_check_suggests_the_closest_known_name() {
        let ast = parse("@floatt\nfn f() : i32 { return 1; }\n");
        let errors = check(&ast);
        assert_eq!(errors.len(), 1);
        assert!(errors[0]
            .hint
            .as_deref()
            .is_some_and(|h| h.starts_with("did you mean `@float`")));
    }

    /// An axis value written as a name of its own is refused, and answered
    /// with the axis form that says it.
    #[test]
    fn test_check_refuses_an_axis_value_as_a_name_and_suggests_the_axis() {
        let ast = parse("@fast\nfn f() : f64 { return 1.0; }\n");
        let errors = check(&ast);
        assert_eq!(errors.len(), 1);
        assert_eq!(errors[0].code, ErrorCode::E0011);
        assert!(errors[0]
            .hint
            .as_deref()
            .is_some_and(|h| h.starts_with("did you mean `@float(fast)`")));
    }

    /// A known annotation where nothing reads it is refused as E0012, one per
    /// kind of site: a declaration of the wrong kind, a method, a field.
    #[test]
    fn test_check_refuses_an_annotation_off_its_sites() {
        for source in [
            "@layout(packed)\nfn f() : i32 { return 1; }\n",
            "@float(fast)\nclass C { constructor() {} }\n",
            "@derive(Eq)\nstruct S { x : i32; }\n",
            "@upsert(\"lookup\")\nfn f(k : i32) : i32 { return k; }\n",
            "class C {\n\
             \x20   constructor() {}\n\
             \x20   @link(symbol = \"m\")\n    fn m(self) : i32 { return 1; }\n\
             }\n",
            "class C {\n\
             \x20   @heat(cold)\n    x : i32,\n\
             \x20   constructor(x : i32) { self.x = x; }\n\
             }\n",
            "class C {\n\
             \x20   @target(os = linux)\n    x : i32,\n\
             \x20   constructor(x : i32) { self.x = x; }\n\
             }\n",
        ] {
            let errors = check(&parse(source));
            assert_eq!(errors.len(), 1, "{source}: {errors:?}");
            assert_eq!(errors[0].code, ErrorCode::E0012, "{source}");
        }
    }

    /// The value half, reported by the same walk: an axis word it lacks is
    /// E0011, two different words E0001, a field it lacks E0011, a second
    /// `@target` E0001.
    #[test]
    fn test_check_reports_malformed_values_once() {
        let cases = [
            (
                "@float(strcit)\nfn f() : f64 { return 1.0; }\n",
                ErrorCode::E0011,
            ),
            (
                "@float(fast)\n@float(strict)\nfn f() : f64 { return 1.0; }\n",
                ErrorCode::E0001,
            ),
            (
                "@link(symbl = \"getpid\")\nextern \"C\" fn f() : i32;\n",
                ErrorCode::E0011,
            ),
            (
                "@target(os = linux)\n@target(arch = x86_64)\nfn f() : i32 { return 1; }\n",
                ErrorCode::E0001,
            ),
        ];
        for (source, code) in cases {
            let errors = check(&parse(source));
            assert_eq!(errors.len(), 1, "{source}: {errors:?}");
            assert_eq!(errors[0].code, code, "{source}");
        }
    }
}
