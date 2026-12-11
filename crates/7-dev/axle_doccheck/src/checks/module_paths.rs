//! Backticked Rust paths into the workspace: `hir_builder::annotation::read`,
//! `axle_sema_kernel::annotation::Registry`, `moved_out::collect_moved_out`.
//!
//! The set of module paths is closed — [`crate::modules::ModuleTree`] reads it
//! out of the crates — so a path whose head names a workspace crate, or a
//! module that exists somewhere in the tree, is a claim that can be decided.
//! It is walked segment by segment: every leading segment must be a module
//! nested in the previous one, and the first that is not must be a name that
//! module defines. Past that name the path leaves the closed set (a method of
//! a type, a variant, a field) and is not judged.
//!
//! A path is **not** a claim, and is left alone, when its head belongs to
//! another namespace that happens to share a spelling with a module here:
//!
//! - Rust's own `std` modules (`mem::take`, `fmt::Result`) — `RUST_STD`;
//! - a crate the workspace depends on (`inkwell::…`, `syn::…`);
//! - Axle source, not Rust: a stdlib module (`text::parseI32`) or the
//!   `target::` namespace a program reads (`target::os`);
//! - a relative head: `self::`, `super::`, and `crate::` — which names no
//!   particular crate, and is also how an Axle example in a comment writes a
//!   path into its own crate (`crate::config::WIDTH`).
//!
//! A segment ending in `_` names a family (`labels::LL_VEC_`) and stands when
//! the module defines a name with that prefix.

use crate::modules::ModuleTree;
use crate::report::{Finding, Rule};
use crate::Scan;

/// The top-level modules of Rust's standard library. A path starting with one
/// is std's, and the workspace has modules that share the spelling (`mem`,
/// `ffi`, `io`), so without this list `mem::take` would be read as a claim
/// about `axle_codegen_lowering::mem`. It is the language's namespace, not this
/// repository's, and changes only with Rust.
const RUST_STD: &[&str] = &[
    "alloc",
    "any",
    "array",
    "ascii",
    "borrow",
    "boxed",
    "cell",
    "char",
    "clone",
    "cmp",
    "collections",
    "convert",
    "default",
    "env",
    "error",
    "f32",
    "f64",
    "ffi",
    "fmt",
    "fs",
    "future",
    "hash",
    "hint",
    "io",
    "iter",
    "marker",
    "mem",
    "net",
    "num",
    "ops",
    "option",
    "os",
    "panic",
    "path",
    "pin",
    "prelude",
    "primitive",
    "process",
    "ptr",
    "rc",
    "result",
    "slice",
    "str",
    "string",
    "sync",
    "task",
    "thread",
    "time",
    "vec",
];

/// Check every backticked module path on every page. Returns the findings and
/// how many paths were claims, so a run that judged none cannot read as a
/// clean one.
pub fn check(scan: &Scan) -> (Vec<Finding>, usize) {
    let mut findings = Vec::new();
    let mut examined = 0usize;
    let tree = &scan.modules;
    for page in &scan.pages {
        for (offset, span) in &page.code_spans {
            for token in path_tokens(span) {
                let Some(verdict) = judge(scan, tree, token) else {
                    continue;
                };
                examined += 1;
                let Err(missing) = verdict else {
                    continue;
                };
                if scan
                    .exceptions
                    .permits(Rule::UnknownModulePath, &page.rel, token)
                {
                    continue;
                }
                findings.push(Finding::new(
                    Rule::UnknownModulePath,
                    &page.rel,
                    page.line_of(*offset),
                    token,
                    missing,
                ));
            }
        }
    }
    (findings, examined)
}

/// Every `a::b(::c)*` in `span` that stands as a whole word.
fn path_tokens(span: &str) -> impl Iterator<Item = &str> {
    span.split(|c: char| !(c.is_alphanumeric() || c == '_' || c == ':'))
        .map(|t| t.trim_matches(':'))
        .filter(|t| t.contains("::") && !t.contains(":::"))
}

/// `None` when `token` is not a claim; `Some(Ok(()))` when the path exists;
/// `Some(Err(what))` naming the first segment that does not.
fn judge(scan: &Scan, tree: &ModuleTree, token: &str) -> Option<Result<(), String>> {
    let segments: Vec<&str> = token.split("::").collect();
    let (head, rest) = segments.split_first()?;
    if !is_module_name(head) || is_foreign_head(scan, tree, head) {
        return None;
    }
    let mut candidates: Vec<usize> = match tree.crate_root(head) {
        Some(root) => vec![root],
        None => tree.named(head).to_vec(),
    };
    if candidates.is_empty() {
        return None;
    }
    for (depth, segment) in rest.iter().enumerate() {
        let nested: Vec<usize> = candidates
            .iter()
            .filter_map(|&m| tree.module(m).child(segment))
            .collect();
        if !nested.is_empty() {
            candidates = nested;
            continue;
        }
        // Opacity is consulted only for the name that ends the path: a
        // segment in the middle of one is claimed to be a module, and the
        // tree knows those without reading a macro.
        let last = depth + 1 == rest.len();
        let defined = |m: &usize| {
            let module = tree.module(*m);
            let outright = if segment.ends_with('_') {
                module.defines_family(segment)
            } else {
                module.defines(segment)
            };
            outright || (last && module.is_opaque())
        };
        if candidates.iter().any(defined) {
            return Some(Ok(()));
        }
        let reached = segments[..=depth].join("::");
        return Some(Err(format!("no module or item `{segment}` in `{reached}`")));
    }
    Some(Ok(()))
}

fn is_module_name(segment: &str) -> bool {
    segment
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_lowercase() || c == '_')
        && segment
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

/// A head that names something other than a module of this workspace.
fn is_foreign_head(scan: &Scan, tree: &ModuleTree, head: &str) -> bool {
    matches!(head, "self" | "super" | "crate" | "std" | "core")
        || RUST_STD.contains(&head)
        || tree.is_external(head)
        || scan.universe.stdlib_modules.contains(head)
        || scan.universe.axle_namespaces.contains(head)
}

#[cfg(test)]
mod tests {
    use super::path_tokens;

    #[test]
    fn test_path_tokens_takes_whole_paths_and_leaves_calls_their_path() {
        let found: Vec<&str> = path_tokens("`a::b::c(x)`, then d::e and f").collect();
        assert_eq!(found, vec!["a::b::c", "d::e"]);
    }

    #[test]
    fn test_path_tokens_ignores_a_lone_word() {
        assert_eq!(path_tokens("plain word").count(), 0);
    }
}
