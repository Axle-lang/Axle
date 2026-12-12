//! Shared `use`-import helpers for code actions and completion.
//!
//! Auto-import needs three things: where a fresh `use` line goes, which
//! names are already in scope (to avoid a duplicate), and how to spell
//! the line from a stdlib metadata module path. Both the code-action
//! quick fix and the completion auto-import path use these.

use std::collections::HashSet;

use ropey::Rope;
use tower_lsp::lsp_types::Position;

use super::conversions;

/// Surface separator of `use` paths and qualified names (`a::b::C`) — the
/// compiler's own separator, re-exported so the surface spelling has one
/// home.
pub use axle_hir_core::naming::QUALIFIED_SEP as PATH_SEP;

/// Prefix of an import line — the `use` keyword plus its mandatory
/// space, for prefix-scanning raw source lines.
pub use axle_lexer::token::USE_PREFIX;

/// Where a fresh `use` line should be inserted: the start of the line
/// after the last top-level `use …;`, or the top of the file when there
/// is none.
pub fn insert_position(rope: &Rope) -> Position {
    let mut after_last_use = 0u32;
    for (idx, text) in conversions::lsp_line_texts(rope).enumerate() {
        if text.trim_start().starts_with(USE_PREFIX) {
            after_last_use = idx as u32 + 1;
        }
    }
    Position::new(after_last_use, 0)
}

/// Leaf names already brought into scope by `use …::Name;` and
/// `use …::{A, B as C};` lines, so an auto-import never duplicates one.
pub fn imported_names(rope: &Rope) -> HashSet<String> {
    let mut out = HashSet::new();
    for line in conversions::lsp_line_texts(rope) {
        let Some(rest) = line.trim().strip_prefix(USE_PREFIX) else {
            continue;
        };
        let rest = rest.trim().trim_end_matches(';').trim();
        if let Some(brace) = rest.find('{') {
            let inner = rest[brace + 1..].trim_end_matches('}');
            for part in inner.split(',') {
                insert_bound_name(&mut out, part);
            }
        } else if let Some(last) = rest.rsplit(PATH_SEP).next() {
            insert_bound_name(&mut out, last);
        }
    }
    out
}

/// The name an import segment binds: the last whitespace-separated token
/// (so `Foo as Bar` binds `Bar`).
fn insert_bound_name(out: &mut HashSet<String>, segment: &str) {
    if let Some(name) = segment.split_whitespace().next_back() {
        out.insert(name.to_string());
    }
}

/// The `use …::Name;\n` line bringing `name` from `module_path` (a
/// `/`-separated metadata path) into scope — matching the full path the
/// compiler's own diagnostic hint suggests, so it always resolves.
pub fn use_line(module_path: &str, name: &str) -> String {
    format!("use {}::{};\n", module_use_path(module_path), name)
}

/// The surface (`::`-separated) spelling of a `/`-separated stdlib
/// metadata module path — the one place that owns this conversion.
pub fn module_use_path(module_path: &str) -> String {
    module_path.replace('/', PATH_SEP)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_insert_position_after_last_use() {
        let r = Rope::from_str("use std::a::A;\nuse std::b::B;\n\nfn main() {}\n");
        assert_eq!(insert_position(&r), Position::new(2, 0));
    }

    #[test]
    fn test_insert_position_top_when_no_use() {
        let r = Rope::from_str("fn main() {}\n");
        assert_eq!(insert_position(&r), Position::new(0, 0));
    }

    #[test]
    fn test_imported_names_single_and_group_and_alias() {
        let r = Rope::from_str(
            "use std::collections::hashmap::HashMap;\n\
             use std::a::{Foo, Bar as Baz};\n",
        );
        let names = imported_names(&r);
        assert!(names.contains("HashMap"));
        assert!(names.contains("Foo"));
        assert!(names.contains("Baz"));
        assert!(!names.contains("Bar"));
    }
}
