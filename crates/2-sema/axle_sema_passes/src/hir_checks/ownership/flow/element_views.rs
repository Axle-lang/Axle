//! The loop variables that are a view of an element a container owns.
//!
//! A class iterated through slots (`nextSlot` / `elementAt`) is lowered to a
//! `while` loop whose first statement reads the next slot off the container
//! (`let $for_slot = container.nextSlot(…)`). The statements that follow bind
//! the loop variable by a call on the same container (`let k =
//! container.elementAt($for_slot)`): `k` is a view of the slot's element, not a
//! copy.
//!
//! A call that may write the container (`remove`, `set`, `clear`, …) can
//! release that element, so the view is dead from that call on.
//!
//! Only a container held in a plain local or parameter is tracked; one reached
//! through a field chain is left alone, which errs toward a missed diagnostic
//! and never a refused program.
//!
//! Entry: a function body. Exit: for each tracked container, the loop variables
//! that view it.

use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::LocalId;
use axle_hir_core::naming;
use axle_hir_core::ty::HirType;

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_stmt, HirVisit};

use super::state::BindingKey;

/// Container binding → the locals that view one of its elements.
#[derive(Default)]
pub(super) struct ElementViews {
    views_of: HashMap<BindingKey, Vec<LocalId>>,
    viewing: HashSet<LocalId>,
}

impl ElementViews {
    /// Read every slot loop of `body`.
    pub(super) fn collect(body: &HirBlock) -> Self {
        let mut scan = Self::default();
        scan.visit_block(body);
        scan
    }

    /// The locals that view an element of `container`.
    pub(super) fn views_of(&self, container: BindingKey) -> &[LocalId] {
        self.views_of.get(&container).map_or(&[], Vec::as_slice)
    }

    /// Whether `local` is a view of a container's element.
    pub(super) fn is_view(&self, local: LocalId) -> bool {
        self.viewing.contains(&local)
    }

    fn record_loop(&mut self, body: &HirBlock) {
        let Some((slot_stmt, rest)) = body.stmts.split_first() else {
            return;
        };
        let Some(container) = slot_read_container(slot_stmt) else {
            return;
        };
        for stmt in rest {
            let HirStmtKind::VariableDecl(decl) = &stmt.kind else {
                continue;
            };
            let Some(init) = &decl.init else {
                continue;
            };
            if call_receiver(init) == Some(container) && views_storage(&decl.ty) {
                self.views_of.entry(container).or_default().push(decl.local);
                self.viewing.insert(decl.local);
            }
        }
    }
}

impl HirVisit for ElementViews {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::While(looped) = &stmt.kind {
            self.record_loop(&looped.body);
        }
        walk_hir_stmt(self, stmt);
    }
}

/// Whether a loop variable of this type can be left naming released storage.
/// A scalar element is copied out of its slot, so it outlives any change to the
/// container; a string, an object or a handle is a pointer into it.
fn views_storage(ty: &HirType) -> bool {
    ty.can_carry_storage() || matches!(ty, HirType::HeapShared(_))
}

/// The container a loop's first statement reads a slot off, when that statement
/// is the compiler-written slot read.
fn slot_read_container(stmt: &HirStmt) -> Option<BindingKey> {
    let HirStmtKind::VariableDecl(decl) = &stmt.kind else {
        return None;
    };
    if decl.name != naming::FOR_SLOT_LOCAL {
        return None;
    }
    call_receiver(decl.init.as_ref()?)
}

/// The plain local or parameter a call's first argument names.
pub(super) fn call_receiver(call: &HirExpr) -> Option<BindingKey> {
    let HirExprKind::Call(call) = &call.peel_transparent().kind else {
        return None;
    };
    plain_binding(call.args.first()?)
}

/// The binding an expression names directly, with no projection.
pub(super) fn plain_binding(expr: &HirExpr) -> Option<BindingKey> {
    match &expr.peel_transparent().kind {
        HirExprKind::Local(id) => Some(BindingKey::Local(*id)),
        HirExprKind::Param(id) => Some(BindingKey::Param(*id)),
        _ => None,
    }
}

/// Source-level tests of the element views of a `for … of` over a container.
/// The views are a loop variable bound by a call on the container, so every
/// program iterates a `HashSet` the stdlib lowers to a slot loop.
#[cfg(test)]
mod tests {
    use crate::error::ErrorCode;
    use crate::tests::{accepts, refusals};

    /// Every diagnostic the source draws is `expected`, and there is at least one.
    fn assert_refused_only_with(source: &str, expected: ErrorCode) {
        let codes = refusals(source);
        assert!(!codes.is_empty(), "the source must be refused");
        assert!(codes.iter().all(|code| *code == expected), "{:?}", codes);
    }

    /// `clear` takes its receiver `mut`, so it may write the set and release the
    /// element the loop variable views; the read after it is a read of freed
    /// storage.
    const VIEW_READ_AFTER_CLEAR: &str = r#"
use std::collections::hashset::HashSet;

fn main() : i32 {
    let set : HashSet<string> = new HashSet<string>();
    set.add("a");
    for k of set {
        set.clear();
        print(k);
    }
    return 0;
}
"#;

    /// `add` also takes its receiver `mut`: the same release, through another
    /// writing method.
    const VIEW_READ_AFTER_ADD: &str = r#"
use std::collections::hashset::HashSet;

fn main() : i32 {
    let set : HashSet<string> = new HashSet<string>();
    set.add("a");
    for k of set {
        set.add("b");
        print(k);
    }
    return 0;
}
"#;

    /// `size` takes its receiver by reference and cannot release an element, so
    /// the loop variable stays live across it.
    const VIEW_READ_AFTER_A_READ_ONLY_CALL: &str = r#"
use std::collections::hashset::HashSet;

fn main() : i32 {
    let set : HashSet<string> = new HashSet<string>();
    set.add("a");
    for k of set {
        set.size();
        print(k);
    }
    return 0;
}
"#;

    /// Clearing a different set releases nothing this loop views.
    const VIEW_READ_AFTER_CLEARING_ANOTHER_SET: &str = r#"
use std::collections::hashset::HashSet;

fn main() : i32 {
    let set : HashSet<string> = new HashSet<string>();
    set.add("a");
    let other : HashSet<string> = new HashSet<string>();
    other.add("z");
    for k of set {
        other.clear();
        print(k);
    }
    return 0;
}
"#;

    /// The element is read before the writing call in the same iteration, so the
    /// read sees a live element. The next iteration binds a fresh view.
    const VIEW_READ_BEFORE_CLEAR_IN_THE_SAME_ITERATION: &str = r#"
use std::collections::hashset::HashSet;

fn main() : i32 {
    let set : HashSet<string> = new HashSet<string>();
    set.add("a");
    for k of set {
        print(k);
        set.clear();
    }
    return 0;
}
"#;

    /// The view is handed to the writing call as its argument: the argument is
    /// read before the call releases the element, so the call itself is clean.
    const VIEW_PASSED_TO_THE_WRITING_CALL_THAT_RELEASES_IT: &str = r#"
use std::collections::hashset::HashSet;

fn main() : i32 {
    let set : HashSet<string> = new HashSet<string>();
    set.add("a");
    for k of set {
        set.remove(k);
    }
    return 0;
}
"#;

    #[test]
    fn test_element_view_read_after_clear_of_its_set_is_e0501() {
        assert_refused_only_with(VIEW_READ_AFTER_CLEAR, ErrorCode::E0501);
    }

    #[test]
    fn test_element_view_read_after_add_to_its_set_is_e0501() {
        assert_refused_only_with(VIEW_READ_AFTER_ADD, ErrorCode::E0501);
    }

    #[test]
    fn test_element_view_read_after_a_read_only_call_is_accepted() {
        assert!(
            accepts(VIEW_READ_AFTER_A_READ_ONLY_CALL),
            "{:?}",
            refusals(VIEW_READ_AFTER_A_READ_ONLY_CALL)
        );
    }

    #[test]
    fn test_element_view_read_after_clearing_another_set_is_accepted() {
        assert!(
            accepts(VIEW_READ_AFTER_CLEARING_ANOTHER_SET),
            "{:?}",
            refusals(VIEW_READ_AFTER_CLEARING_ANOTHER_SET)
        );
    }

    #[test]
    fn test_element_view_read_before_the_clear_in_its_iteration_is_accepted() {
        assert!(
            accepts(VIEW_READ_BEFORE_CLEAR_IN_THE_SAME_ITERATION),
            "{:?}",
            refusals(VIEW_READ_BEFORE_CLEAR_IN_THE_SAME_ITERATION)
        );
    }

    #[test]
    fn test_element_view_passed_to_the_releasing_call_is_accepted() {
        assert!(
            accepts(VIEW_PASSED_TO_THE_WRITING_CALL_THAT_RELEASES_IT),
            "{:?}",
            refusals(VIEW_PASSED_TO_THE_WRITING_CALL_THAT_RELEASES_IT)
        );
    }
}
