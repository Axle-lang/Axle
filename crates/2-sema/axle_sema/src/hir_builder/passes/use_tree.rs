//! Classifying the leaves of a `use` tree.
//!
//! One `use` line can name a namespace, a symbol, or a mix of both, and the
//! syntax does not distinguish them: `use std::io;` and `use std::io::File;`
//! differ only in whether the last segment happens to be a module. So the
//! stdlib's module list is what decides, and this is where it is consulted.
//!
//! Entry: the declaration's path prefix and its tree. Exit: the module
//! aliases, and the symbol leaves **with the module path the author wrote**.
//! That last part is the whole reason this is a type and not a pair of
//! strings: the leaf alone cannot say whether the import is legitimate —
//! `malloc` exists, and `use std::io::malloc;` still names a group that does
//! not hold it — so the path travels with the name to
//! [`preregister_ids`](super::preregister_ids), which asks.

use axle_hir::stdlib_metadata::StdlibMetadata;

/// Classify `use` tree leaves into **symbol** imports (a specific
/// function / class / type) vs **module** imports (a Rust-style
/// namespace covering one or more stdlib modules).
///
/// Each leaf carries its full segment path (`use std::math::sqrt`
/// → `["std", "math", "sqrt"]`). A leaf is a *module* alias when
/// `segments.join("/")` either matches an existing stdlib module
/// path exactly (e.g. `std/math`) or is a strict prefix of one
/// (e.g. `std` is a prefix of `std/math`, `std/io`, …). Otherwise
/// it's treated as a symbol.
///
/// One `(alias, target)` pair recovered by `classify_use_bindings` for a
/// **module** alias: `target` is the slash-joined namespace prefix.
pub(super) type UseBinding = (String, String);

/// One **symbol** leaf of a `use` tree.
///
/// The written module travels with the name because the leaf alone cannot
/// say whether the import is legitimate: `malloc` exists, and
/// `use std::io::malloc;` still names a group that does not hold it. Keeping
/// the path is what lets [`on_use`](super::preregister_ids) ask.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::hir_builder) struct SymbolImport {
    /// The name bound in the importing scope — the `as` alias, or the leaf.
    pub(in crate::hir_builder) alias: String,
    /// The stdlib symbol the alias names.
    pub(in crate::hir_builder) name: String,
    /// The module path as the author wrote it, slash-joined
    /// (`std/ffi/libc/mem`). Empty for a leaf with no prefix at all.
    pub(in crate::hir_builder) written_module: String,
}

/// Returns the symbol leaves and the module aliases of one `use` tree.
pub(in crate::hir_builder) fn classify_use_bindings(
    decl_path: &[axle_ast::declaration::PathSegment],
    tree: &axle_ast::declaration::UseTree,
    stdlib: &axle_hir::stdlib_metadata::StdlibMetadata,
) -> (Vec<SymbolImport>, Vec<UseBinding>) {
    let mut symbols = Vec::new();
    let mut modules = Vec::new();
    let prefix: Vec<String> = decl_path.iter().map(|s| s.name.clone()).collect();
    walk_use_classify(&prefix, tree, stdlib, &mut symbols, &mut modules);
    (symbols, modules)
}

fn walk_use_classify(
    prefix: &[String],
    tree: &axle_ast::declaration::UseTree,
    stdlib: &StdlibMetadata,
    symbols: &mut Vec<SymbolImport>,
    modules: &mut Vec<UseBinding>,
) {
    use axle_ast::declaration::{UseItem, UseTree};
    match tree {
        UseTree::Leaf { name, alias, .. } => {
            classify_leaf(prefix, name, alias, stdlib, symbols, modules)
        }
        UseTree::Group(items) => {
            for item in items {
                match item {
                    UseItem::Leaf { name, alias, .. } => {
                        classify_leaf(prefix, name, alias, stdlib, symbols, modules)
                    }
                    UseItem::Nested { segment, tree } => {
                        let mut extended: Vec<String> = prefix.to_vec();
                        extended.push(segment.name.clone());
                        walk_use_classify(&extended, tree, stdlib, symbols, modules);
                    }
                }
            }
        }
    }
}

fn classify_leaf(
    prefix: &[String],
    name: &str,
    alias: &Option<String>,
    stdlib: &StdlibMetadata,
    symbols: &mut Vec<SymbolImport>,
    modules: &mut Vec<UseBinding>,
) {
    let local = alias.clone().unwrap_or_else(|| name.to_string());
    let full: Vec<String> = prefix
        .iter()
        .cloned()
        .chain(std::iter::once(name.to_string()))
        .collect();
    // A short module spelling (`std::math`) reaches its thematically-filed
    // module (`std/numeric/math`) by its last segment — derived from the module
    // list itself, so a new module needs no entry anywhere.
    let joined_raw = full.join("/");
    let joined = stdlib.canonical_module_path(&joined_raw).to_string();
    let exact = stdlib.modules.iter().any(|m| m.path == joined);
    let prefix_of_some = stdlib
        .modules
        .iter()
        .any(|m| m.path.starts_with(&format!("{}/", joined)));
    if exact || prefix_of_some {
        modules.push((local, joined));
    } else {
        symbols.push(SymbolImport {
            alias: local,
            name: name.to_string(),
            written_module: prefix.join("/"),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_ast::declaration::{PathSegment, UseTree};
    use axle_diagnostics::Span;
    use axle_hir::stdlib_metadata::{HirModuleExport, StdlibMetadata, StdlibModule};

    /// One path segment with a dummy span.
    fn seg(name: &str) -> PathSegment {
        PathSegment {
            name: name.to_string(),
            span: Span::dummy(),
        }
    }

    /// A `[seg, seg, …]` prefix path from `::`-style components.
    fn path(parts: &[&str]) -> Vec<PathSegment> {
        parts.iter().map(|p| seg(p)).collect()
    }

    /// A single-leaf `use` tail (`name`, no `as` alias).
    fn leaf(name: &str) -> UseTree {
        UseTree::Leaf {
            name: name.to_string(),
            alias: None,
            span: Span::dummy(),
        }
    }

    /// Metadata exposing the modules `std/io` and `std/io/path`. A leaf whose
    /// joined path matches one exactly — or is a strict prefix of one —
    /// classifies as a module.
    fn meta_with_modules() -> StdlibMetadata {
        let mut meta = StdlibMetadata::empty();
        for p in ["std/io", "std/io/path"] {
            meta.modules.push(StdlibModule {
                path: p.to_string(),
                hir: HirModuleExport::default(),
            });
        }
        meta
    }

    /// `use std::io::println;` — the final leaf names a symbol (its joined
    /// path is not a module and not a module prefix), so it lands in the
    /// symbol bucket keyed by its original name.
    #[test]
    fn test_classify_use_bindings_symbol_leaf_is_symbol() {
        let meta = meta_with_modules();
        let (symbols, modules) =
            classify_use_bindings(&path(&["std", "io"]), &leaf("println"), &meta);
        assert_eq!(
            symbols,
            vec![SymbolImport {
                alias: "println".to_string(),
                name: "println".to_string(),
                written_module: "std/io".to_string(),
            }]
        );
        assert!(
            modules.is_empty(),
            "a symbol leaf must not classify as a module"
        );
    }

    /// `use std::io;` — the joined path `std/io` matches a module exactly,
    /// so it is a module alias (target = the slash-joined path).
    #[test]
    fn test_classify_use_bindings_exact_module_is_module() {
        let meta = meta_with_modules();
        let (symbols, modules) = classify_use_bindings(&path(&["std"]), &leaf("io"), &meta);
        assert!(
            symbols.is_empty(),
            "an exact module path must not be a symbol"
        );
        assert_eq!(modules, vec![("io".to_string(), "std/io".to_string())]);
    }

    /// `use std;` — `std` is a strict prefix of `std/io`, so it
    /// classifies as a (namespace) module rather than a symbol.
    #[test]
    fn test_classify_use_bindings_prefix_of_module_is_module() {
        let meta = meta_with_modules();
        let (symbols, modules) = classify_use_bindings(&[], &leaf("std"), &meta);
        assert!(
            symbols.is_empty(),
            "a module-prefix leaf must not be a symbol"
        );
        assert_eq!(modules, vec![("std".to_string(), "std".to_string())]);
    }

    /// With no modules known, every leaf falls through to the symbol
    /// bucket — the error-case calibration (an unknown name is a symbol,
    /// not silently dropped).
    #[test]
    fn test_classify_use_bindings_unknown_name_is_symbol() {
        let meta = StdlibMetadata::empty();
        let (symbols, modules) = classify_use_bindings(&path(&["dep"]), &leaf("Widget"), &meta);
        assert_eq!(
            symbols,
            vec![SymbolImport {
                alias: "Widget".to_string(),
                name: "Widget".to_string(),
                written_module: "dep".to_string(),
            }]
        );
        assert!(modules.is_empty());
    }

    /// The written module travels with the symbol. It is the only thing that
    /// distinguishes `use std::io::malloc;` from `use std::libc::malloc;` —
    /// the leaf is identical, and before the path was carried both bound the
    /// same name.
    #[test]
    fn test_classify_use_bindings_symbol_carries_its_written_module() {
        let meta = meta_with_modules();
        let (symbols, _) =
            classify_use_bindings(&path(&["std", "io", "path"]), &leaf("basename"), &meta);
        assert_eq!(symbols.len(), 1);
        assert_eq!(symbols[0].written_module, "std/io/path");
        assert_eq!(symbols[0].name, "basename");
    }

    /// An `as` alias renames the binding without changing what is imported, so
    /// the two names are recorded apart.
    #[test]
    fn test_classify_use_bindings_alias_is_kept_apart_from_the_name() {
        let meta = meta_with_modules();
        let tree = UseTree::Leaf {
            name: "println".to_string(),
            alias: Some("say".to_string()),
            span: Span::dummy(),
        };
        let (symbols, _) = classify_use_bindings(&path(&["std", "io"]), &tree, &meta);
        assert_eq!(symbols.len(), 1);
        assert_eq!(symbols[0].alias, "say");
        assert_eq!(symbols[0].name, "println");
        assert_eq!(symbols[0].written_module, "std/io");
    }
}
