//! A `string` the frame alone releases, bound again on each turn of a loop,
//! gives back the previous turn's buffer first.
//!
//! Outside a machine, codegen frees such a string at the end of each turn. In a
//! frame it is a field the teardown releases once, so every turn but the last
//! would lose its buffer.
//!
//! Entry: the body still names its locals and its loops. Exit: each binding a
//! loop repeats is preceded by a `StringFree` of the local, which
//! [`super::release_nulling`] pairs with a null: the first turn frees a null
//! slot, and a raise before the new value is stored leaves nothing to free twice.

use std::collections::HashSet;
use std::mem;

use axle_hir_core::ids::LocalId;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::ReleaseShape;

use axle_hir::build::{HeldValue, NodeBuilder, Release};
use axle_hir::expr::HirExprKind;
use axle_hir::program::{HirFunction, NodeIdAllocator};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_block_mut, walk_hir_stmt_mut, HirVisitMut};

use super::super::synth;

/// Release ahead of each binding of `f` that a loop repeats.
pub(in super::super) fn run(f: &mut HirFunction, ids: &mut NodeIdAllocator) {
    let owned = f.locals_stamped(|local| local.owns_ffi_string);
    if owned.is_empty() {
        return;
    }
    let mut strings = ReboundStrings {
        owned,
        ids,
        loops_open: 0,
    };
    strings.visit_block(&mut f.body);
}

struct ReboundStrings<'a> {
    /// The locals whose buffer nothing in the body releases.
    owned: HashSet<LocalId>,
    ids: &'a mut NodeIdAllocator,
    loops_open: u32,
}

impl NodeBuilder for ReboundStrings<'_> {
    fn node_ids(&mut self) -> &mut NodeIdAllocator {
        self.ids
    }
}

impl HirVisitMut for ReboundStrings<'_> {
    fn visit_stmt(&mut self, stmt: &mut HirStmt) {
        let turns = u32::from(stmt.kind.is_loop());
        self.loops_open += turns;
        walk_hir_stmt_mut(self, stmt);
        self.loops_open -= turns;
    }

    fn visit_block(&mut self, block: &mut HirBlock) {
        walk_hir_block_mut(self, block);
        if self.loops_open == 0 {
            return;
        }
        for stmt in mem::take(&mut block.stmts) {
            block.stmts.extend(self.release_ahead_of(&stmt));
            block.stmts.push(stmt);
        }
    }
}

impl ReboundStrings<'_> {
    /// The release of the buffer `stmt` is about to bind over, if it binds one.
    fn release_ahead_of(&mut self, stmt: &HirStmt) -> Option<HirStmt> {
        let local = bound_by(stmt).filter(|local| self.owned.contains(local))?;
        let span = synth(stmt.span);
        let previous = self.build_expr(span, HirType::String, HirExprKind::Local(local));
        let release = Release::Owned(ReleaseShape::String);
        Some(release.statement_over(HeldValue::unproven(previous), self, span))
    }
}

/// The local `stmt` declares, itself or as the start of a `for`.
#[allow(clippy::wildcard_enum_match_arm)] // no other statement declares one
fn bound_by(stmt: &HirStmt) -> Option<LocalId> {
    match &stmt.kind {
        HirStmtKind::VariableDecl(decl) => Some(decl.local),
        HirStmtKind::ForLoop(looping) => looping.init.as_deref().and_then(bound_by),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use axle_hir::visitor::{walk_hir_stmt, HirVisit};

    use super::*;
    use crate::tests::{analyze_code_uninlined, user_fn};

    /// Counts the string releases of a body.
    #[derive(Default)]
    struct Releases {
        count: usize,
    }

    impl HirVisit for Releases {
        fn visit_stmt(&mut self, stmt: &HirStmt) {
            self.count += usize::from(matches!(stmt.kind, HirStmtKind::StringFree(_)));
            walk_hir_stmt(self, stmt);
        }
    }

    fn releases_in(body: &str) -> usize {
        let source = format!(
            "fn probe(n : i32, seed : string) : i32 {{\n{body}\n}}\n\
             fn main() : i32 {{ return 0; }}\n"
        );
        let hir = analyze_code_uninlined(&source);
        let mut probe = user_fn(&hir, "probe").clone();
        run(&mut probe, &mut NodeIdAllocator::new(u32::MAX / 2));
        let mut releases = Releases::default();
        releases.visit_block(&probe.body);
        releases.count
    }

    #[test]
    fn test_rebound_strings_each_turn_releases_the_last_one() {
        for looping in [
            "var i : i32 = 0; while (i < n) { let t : string = seed + \"x\"; i = i + t.length; } return i;",
            "var i : i32 = 0; do { let t : string = seed + \"x\"; i = i + t.length; } while (i < n); return i;",
            "var s : i32 = 0; for (i of 0..n) { let t : string = i.toString(); s = s + t.length; } return s;",
            "var s : i32 = 0; for (var i : i32 = 0; i < n; i = i + 1) { let t : string = i.toString(); s = s + t.length; } return s;",
        ] {
            assert_eq!(releases_in(looping), 1, "{looping}");
        }
    }

    #[test]
    fn test_rebound_strings_a_binding_deep_in_a_turn_is_released() {
        let deep = "var i : i32 = 0;
            while (i < n) {
                if (i > 1) { if (i > 2) { let t : string = i.toString(); i = i + t.length; } }
                i = i + 1;
            }
            return i;";
        assert_eq!(releases_in(deep), 1);
    }

    #[test]
    fn test_rebound_strings_a_string_bound_once_is_left_to_the_frame() {
        let once = "let t : string = seed + \"x\"; var i : i32 = 0;
            while (i < n) { i = i + t.length; }
            return i;";
        assert_eq!(releases_in(once), 0);
    }

    /// The start of a `for` runs once per turn of the loop around it, and once
    /// in all when nothing is around it.
    #[test]
    fn test_rebound_strings_the_start_of_a_for_repeats_with_the_loop_around_it() {
        let inner = "for (let t : string = n.toString(); s < t.length; s = s + 1) { }";
        let nested = format!("var s : i32 = 0; while (s < n) {{ {inner} s = s + 1; }} return s;");
        let alone = format!("var s : i32 = 0; {inner} return s;");
        assert_eq!(releases_in(&nested), 1);
        assert_eq!(releases_in(&alone), 0);
    }

    /// A string that leaves the turn is somebody else's to release.
    #[test]
    fn test_rebound_strings_a_string_that_escapes_is_left_alone() {
        let kept = "var last : string = seed; var i : i32 = 0;
            while (i < n) { let t : string = seed + \"x\"; last = t; i = i + 1; }
            return last.length;";
        assert_eq!(releases_in(kept), 0);
    }
}
