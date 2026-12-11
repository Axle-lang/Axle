//! What each function of a source declares about how it binds — its `@wait`
//! and `@link` — for a caller holding the AST alone.
//!
//! Pipeline role: not a step of the pipeline. The stdlib build exports each
//! module's surface before any is lowered, so a sibling must already know
//! whether a native parks and which symbol it links to. This runs exactly what
//! lowering runs, off one [`LoweringOptions`]: `target_filter`,
//! `annotation::members`, the site classification, the vocabulary and
//! [`DeclaredBinding::from_resolved`].
//!
//! Entry: an unfiltered AST and its options. Exit: one [`DeclaredBinding`] per
//! selected function, keyed by the name `HirFunction::name` carries
//! (`Type.method` for a method). A refusal states nothing here; the source's
//! own compilation reports it.

use std::collections::HashMap;

use axle_hir_core::naming;
use axle_hir_core::verdict::Wait;

use axle_ast::declaration::{Annotation, DeclarationKind};
use axle_ast::program::Program;

use super::target_filter;
use crate::hir_builder::annotation::{self, methods, DeclaredBinding, Site, Vocabulary};
use crate::hir_builder::ctx::LoweringOptions;

/// What a function declaring nothing binds by.
static UNDECLARED: DeclaredBinding = DeclaredBinding {
    wait: Wait::Returns,
    link_symbol: None,
};

/// The binding of every function a source's compilation selects, by the name
/// it lowers under.
#[derive(Debug, Default, Clone)]
pub struct DeclaredBindings {
    by_name: HashMap<String, DeclaredBinding>,
}

impl DeclaredBindings {
    /// The binding of the function that lowers under `hir_name`. A name the
    /// source does not declare — a synthesised constructor, a sibling's
    /// function — declares nothing.
    pub fn of(&self, hir_name: &str) -> &DeclaredBinding {
        self.by_name.get(hir_name).unwrap_or(&UNDECLARED)
    }
}

/// Every function `program` declares and its compilation under `lowering`
/// selects, with the binding its annotations declare.
pub fn declared_bindings(program: &Program, lowering: &LoweringOptions) -> DeclaredBindings {
    let vocabulary = lowering.annotations();
    // A predicate that cannot be read keeps its declaration; the compilation
    // that lowers this source reports it.
    let (selected, _unread_predicates) = target_filter::apply(program, &lowering.target_facts);
    let mut by_name = HashMap::new();
    for decl in &selected.declarations {
        match &decl.kind {
            DeclarationKind::Function(f) => {
                let site = Site::of_function(f);
                by_name.insert(f.name.clone(), binding(&decl.annotations, site, vocabulary));
            }
            DeclarationKind::Variable(_)
            | DeclarationKind::Struct(_)
            | DeclarationKind::Class(_)
            | DeclarationKind::Exception(_)
            | DeclarationKind::Trait(_)
            | DeclarationKind::Impl(_)
            | DeclarationKind::Enum(_)
            | DeclarationKind::TypeAlias(_)
            | DeclarationKind::Use(_) => {}
        }
        for method in methods(decl) {
            let site = Site::of_method(method.decl);
            by_name.insert(
                naming::llvm_name(method.owner, &method.decl.name),
                binding(&method.decl.annotations, site, vocabulary),
            );
        }
    }
    DeclaredBindings { by_name }
}

fn binding(annotations: &[Annotation], site: Site, vocabulary: Vocabulary) -> DeclaredBinding {
    DeclaredBinding::from_resolved(&annotation::read(annotations, site, vocabulary))
}

#[cfg(test)]
mod tests {
    use axle_common::target::{Arch, Platform, Target, TargetFacts};

    use super::*;

    fn parse(source: &str) -> Program {
        let tokens = axle_lexer::tokenize(source).expect("lex");
        axle_parser::parse(tokens).expect("parse")
    }

    /// The options a stdlib module is lowered under.
    fn stdlib_options() -> LoweringOptions {
        LoweringOptions {
            is_stdlib_module: true,
            ..LoweringOptions::default()
        }
    }

    fn stdlib_bindings(source: &str) -> DeclaredBindings {
        declared_bindings(&parse(source), &stdlib_options())
    }

    #[test]
    fn test_declared_bindings_native_function_parks() {
        let bindings = stdlib_bindings("@wait(parks)\nextern \"C\" fn recv() : i32;\n");
        assert_eq!(bindings.of("recv").wait, Wait::Parks);
    }

    /// A method is found under the name it lowers under, not its bare name.
    #[test]
    fn test_declared_bindings_native_method_parks_under_its_lowered_name() {
        let bindings = stdlib_bindings(
            "class Chan {\n\
             \x20   constructor() {}\n\
             \x20   @wait(parks)\n\
             \x20   extern \"C\" fn receive(self) : i32;\n\
             }\n",
        );
        assert_eq!(
            bindings.of(&naming::llvm_name("Chan", "receive")).wait,
            Wait::Parks
        );
        assert_eq!(bindings.of("receive").wait, Wait::Returns);
    }

    #[test]
    fn test_declared_bindings_undeclared_binds_by_default() {
        let bindings = stdlib_bindings("extern \"C\" fn recv() : i32;\n");
        assert_eq!(*bindings.of("recv"), DeclaredBinding::default());
    }

    /// A word outside the axis is refused by the checker; the reading states
    /// nothing for it rather than guessing.
    #[test]
    fn test_declared_bindings_unknown_word_returns() {
        let bindings = stdlib_bindings("@wait(sometimes)\nextern \"C\" fn recv() : i32;\n");
        assert_eq!(bindings.of("recv").wait, Wait::Returns);
    }

    /// To a program `@wait` is unknown, so it states nothing — the reading
    /// agrees with the E0011 the checker reports.
    #[test]
    fn test_declared_bindings_program_reads_no_wait() {
        let ast = parse("@wait(parks)\nextern \"C\" fn recv() : i32;\n");
        let bindings = declared_bindings(&ast, &LoweringOptions::default());
        assert_eq!(bindings.of("recv").wait, Wait::Returns);
    }

    /// One name declared for two targets: the binding is the one the
    /// compilation selects, as its lowering sees it.
    #[test]
    fn test_declared_bindings_link_symbol_follows_the_selected_target() {
        let ast = parse(
            "@target(os = linux)\n@link(symbol = \"getpid\")\nextern \"C\" fn pid() : i32;\n\
             @target(os = windows)\n@link(symbol = \"_getpid\")\nextern \"C\" fn pid() : i32;\n",
        );
        for (os, symbol) in [(Platform::Linux, "getpid"), (Platform::Windows, "_getpid")] {
            let options = LoweringOptions {
                target_facts: TargetFacts::from(Target {
                    os,
                    arch: Arch::X86_64,
                }),
                ..stdlib_options()
            };
            let bindings = declared_bindings(&ast, &options);
            assert_eq!(
                bindings.of("pid").link_symbol.as_deref(),
                Some(symbol),
                "{}",
                os.name()
            );
        }
    }
}
