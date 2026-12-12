//! The native libraries a program's `extern "C" from "lib" { … }` blocks owe
//! the link line.
//!
//! Pipeline role: read off the programs that survived `@target` selection, so
//! a block selected away, or with no member, links nothing. The one place that
//! folds each import's `FunctionDecl::extern_from` into the list published on
//! `HirProgram::link_libs`.

use axle_ast::declaration::DeclarationKind;
use axle_ast::program::Program;

/// Every library the imports of `programs` name, first occurrence first, each
/// once — the order the manifests and sources wrote them in.
pub fn named_by<'a>(programs: impl IntoIterator<Item = &'a Program>) -> Vec<String> {
    let mut libs: Vec<String> = Vec::new();
    for decl in programs.into_iter().flat_map(|p| &p.declarations) {
        let DeclarationKind::Function(function) = &decl.kind else {
            continue;
        };
        if let Some(origin) = &function.extern_from {
            if !libs.contains(&origin.lib) {
                libs.push(origin.lib.clone());
            }
        }
    }
    libs
}

#[cfg(test)]
mod tests {
    use axle_common::target::{Arch, Platform, Target, TargetFacts};

    use crate::hir_builder::pre_passes::target_filter::apply;

    use super::*;

    const SOURCE: &str =
        "@target(os = windows) extern \"C\" from \"winmm\" { fn timeBeginPeriod(ms : i32) : i32; }
         @target(os = linux) extern \"C\" from \"m\" { fn fabs(v : f64) : f64; }
         extern \"C\" from \"z\" { fn crc() : i32; fn adler() : i32; }
         fn main() : i32 { return 0; }";

    fn libs_for(source: &str, os: Platform) -> Vec<String> {
        let tokens = axle_lexer::tokenize(source).expect("lex");
        let program = axle_parser::parse(tokens).expect("parse");
        let (selected, errors) = apply(
            &program,
            &TargetFacts::from(Target {
                os,
                arch: Arch::X86_64,
            }),
        );
        assert!(errors.is_empty());
        named_by([&*selected])
    }

    /// A block selected away takes its library off the link line; a block
    /// with no `@target` keeps its own everywhere, once however many members
    /// import from it.
    #[test]
    fn test_named_by_drops_the_library_of_a_block_selected_away() {
        assert_eq!(
            libs_for(SOURCE, Platform::Linux),
            vec!["m".to_string(), "z".to_string()]
        );
        assert_eq!(
            libs_for(SOURCE, Platform::Windows),
            vec!["winmm".to_string(), "z".to_string()]
        );
    }

    /// A member's own `@target` narrows its block's: a library stays only
    /// while some declaration importing from it does.
    #[test]
    fn test_named_by_drops_a_library_whose_members_are_all_narrowed_away() {
        let source = "extern \"C\" from \"k\" {
                 @target(os = windows) fn onlyWindows() : i32;
                 fn everywhere() : i32;
             }
             extern \"C\" from \"w\" { @target(os = windows) fn nowhereElse() : i32; }
             fn main() : i32 { return 0; }";
        assert_eq!(libs_for(source, Platform::Linux), vec!["k".to_string()]);
        assert_eq!(
            libs_for(source, Platform::Windows),
            vec!["k".to_string(), "w".to_string()]
        );
    }

    /// The same library named by two programs is asked of the linker once.
    #[test]
    fn test_named_by_deduplicates_across_programs() {
        let program = |source: &str| {
            axle_parser::parse(axle_lexer::tokenize(source).expect("lex")).expect("parse")
        };
        let first = program("extern \"C\" from \"z\" { fn crc() : i32; }");
        let second = program(
            "extern \"C\" from \"z\" { fn adler() : i32; }
             extern \"C\" from \"m\" { fn fabs(v : f64) : f64; }",
        );
        assert_eq!(
            named_by([&first, &second]),
            vec!["z".to_string(), "m".to_string()]
        );
    }
}
