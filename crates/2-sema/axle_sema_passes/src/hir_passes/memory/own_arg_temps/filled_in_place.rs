//! A name declared ahead of the statement and given its value where the value
//! stands.
//!
//! An owed argument behind an operand that pins the order can be neither moved
//! ahead of that operand nor named in a block of its own, whose end would
//! release it before the call reads it. So its name and its value part:
//!
//! ```text
//! both(h.view(), made(2));
//!
//! var t : Node | null = null;             released with the scope of the statement
//! both(h.view(), { t = made(2); t });     made after h.view(), as written
//! ```
//!
//! A path that leaves before the store releases the null, which frees nothing. A text needs
//! no null: its name is declared without a value, and frees nothing until it has one.
//!
//! The name is released by its type, as an object of the heap, so whatever it is
//! given is built there ([`Binder::store_into`]). An object left in the frame or in
//! the arena would be reclaimed a second time with its tier.
//!
//! Entry: an argument its caller owes a release for. Exit: the declaration to
//! place ahead of the statement, and a block in the argument's place.

use std::mem;

use axle_common::lang::Mutability;
use axle_hir_core::ids::{HirNodeId, LocalId};
use axle_hir_core::naming;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::AllocEscape;

use axle_hir::build::NodeBuilder;
use axle_hir::expr::{HirAllocation, HirAssignExpr, HirExpr, HirExprKind, HirLValue};
use axle_hir::program::NodeIdAllocator;
use axle_hir::stmt::{HirStmt, HirStmtKind, HirVariableDecl};

use axle_sema_decisions::{record, Blocker, Decision, Outcome, Subject};

use super::Binder;

impl NodeBuilder for Binder<'_> {
    fn node_ids(&mut self) -> &mut NodeIdAllocator {
        self.ids
    }
}

impl Binder<'_> {
    /// Whether a name of type `ty` can wait at null for its value. A struct is
    /// its own storage: no null stands for one that is not made yet.
    pub(super) fn can_start_at_null(ty: &HirType) -> bool {
        !matches!(ty.peel_nullable(), HirType::User(_))
    }

    /// How the name of an operand is spelled.
    pub(super) fn spelling_for(&self, operand: &HirExpr) -> fn(LocalId) -> String {
        match self.is_an_unnamed_text(operand) {
            true => naming::string_temp_name,
            false => naming::own_argument_temp,
        }
    }

    /// Name `owed` where it stands, and return the declaration of the name.
    pub(super) fn fill_in_place(&mut self, owed: &mut HirExpr) -> HirStmt {
        let (span, ty) = (owed.span, owed.ty.clone());
        let (waiting, start) = match ty.is_string() {
            true => (ty.clone(), None),
            false => {
                let nullable = ty.clone().or_null();
                let null = self.build_expr(span, nullable.clone(), HirExprKind::NullLiteral);
                (nullable, Some(null))
            }
        };
        let name_of = self.spelling_for(owed);
        let name = self.minter.fresh(name_of, waiting.clone(), span);

        let mut filling = self.lift_operand(owed);
        let mut read = self.build_expr(span, waiting.clone(), HirExprKind::Local(name));
        if ty != waiting {
            read.read_as_present(self.ids);
        }
        let mut value = mem::replace(owed, read);
        value.lift_into_nullable(self.ids, &waiting);
        filling.push(self.store_into(name, value));
        self.yield_after(filling, owed);

        HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: name,
                name: name_of(name),
                ty: waiting,
                init: start,
                mutability: Mutability::Mutable,
            }),
            span,
        )
    }

    /// `name = value;`, both of one type, for a name released by its type.
    pub(super) fn store_into(&mut self, name: LocalId, mut value: HirExpr) -> HirStmt {
        build_on_the_heap(&mut value);
        let (span, ty) = (value.span, value.ty.clone());
        let store = HirExprKind::Assign(HirAssignExpr {
            target: HirLValue::Local(name),
            value: Box::new(value),
        });
        let store = self.build_expr(span, ty, store);
        HirStmt::new(HirStmtKind::Expression(store), span)
    }
}

/// Build on the heap every object `value` may be, for a name to release.
///
/// The escape analysis read them inside the expression that yielded them, where they
/// left it for good. Given to a name, they are that name's: its release serves them and
/// whatever a call handed over beside them.
pub(super) fn build_on_the_heap(value: &mut HirExpr) {
    value.for_each_value_leaf_mut(&mut |leaf| match &mut leaf.kind {
        // The name's type is often wider than the object's: a base, or a nullable.
        HirExprKind::Cast(cast) => build_on_the_heap(&mut cast.expr),
        _ => build_object_on_the_heap(leaf),
    });
}

/// [`build_on_the_heap`] for a value that is one object, or no object at all.
fn build_object_on_the_heap(made: &mut HirExpr) {
    let object = match mem::replace(&mut made.kind, HirExprKind::Error) {
        HirExprKind::HeapAlloc(object) => object,
        HirExprKind::StackAlloc(object) => {
            note_taken_back(made.id, "the frame");
            object
        }
        HirExprKind::ArenaAlloc(object) => {
            note_taken_back(made.id, "the arena");
            object.rebuilt_on_the_heap()
        }
        kind => {
            made.kind = kind;
            return;
        }
    };
    made.kind = HirExprKind::HeapAlloc(HirAllocation {
        escape: AllocEscape::SharesAHeapSlot,
        ..object
    });
}

/// File that the object made at `site` is taken back from `tier`.
fn note_taken_back(site: HirNodeId, tier: &'static str) {
    record(|| Decision {
        pass: "own_arg_temps",
        function: None,
        node: Some(site),
        subject: Subject::AllocationTier,
        outcome: Outcome::Declined(Blocker::SharesAHeapSlot),
        detail: format!("{tier} gives it back: a name releases it as an object of the heap"),
    });
}

#[cfg(test)]
mod tests {
    use axle_hir_core::naming::OWN_TEMP_PREFIX;

    use axle_hir::program::HirFunction;
    use axle_hir::visitor::{walk_hir_expr, walk_hir_function, HirVisit};

    use crate::tests;

    use super::*;

    /// `held.view()` acts and hands back an object of `held`: it pins the order.
    /// Each maker loops, so no inliner turns the call into the allocation.
    const MAKERS: &str = "class Node { pub n : i64; Node(n : i64) { self.n = n; } }
struct Spot { x : i64; }
class Held {
    item : Node;
    Held() { self.item = new Node(1); }
    pub fn view(self) : Node { return self.item; }
    pub fn spot(self) : Spot { return Spot { x: turns(self.item.n) }; }
}
struct Pack { item : Node; }
fn turns(n : i64) : i64 { var k : i64 = 0; while (k < n) { k = k + 1; } return k; }
fn make(n : i64) : Node { return new Node(turns(n)); }
fn counted(n : i64) : Shared<Node> { return share new Node(turns(n)); }
fn row(n : i64) : i64[] { return new i64[turns(n)]; }
fn pack(n : i64) : Pack { return Pack { item: make(n) }; }
fn both(a : Node, b : Node) : i64 { return a.n + b.n; }
fn three(a : Node, b : Node, c : Node) : i64 { return a.n + b.n + c.n; }
fn keep(a : Node, own b : Node) : i64 { return a.n + b.n; }
fn with_count(a : Node, b : Shared<Node>) : i64 { return a.n + b.n; }
fn with_row(a : Node, b : i64[]) : i64 { return a.n + b.length; }
fn with_pack(a : Node, b : Pack) : i64 { return a.n + b.item.n; }
fn relay(a : Node, b : Node) : Node { return make(a.n + b.n); }
fn beside(a : Spot, b : Node) : i64 { return a.x + b.n; }
fn relay_beside(a : Spot, b : Node) : Node { return make(a.x + b.n); }
";

    /// How the temporaries of one body were given their value.
    #[derive(Debug, PartialEq, Eq)]
    struct Named {
        /// Declared with it.
        with_its_value: usize,
        /// Declared at null and filled where the value stands.
        filled_in_place: usize,
    }

    /// The owned temporaries of `caller(held)`, whose body is `body`.
    fn named_in(body: &str) -> Named {
        let source = format!("{MAKERS}fn caller(held : Held, n : i64) : i64 {{ {body} }}\n");
        let program = tests::analyze_code_uninlined(&source);
        let (filled, valued): (Vec<_>, Vec<_>) = tests::user_fn(&program, "caller")
            .locals
            .iter()
            .filter(|local| local.name.starts_with(OWN_TEMP_PREFIX))
            .partition(|local| matches!(local.ty, HirType::Nullable(_)));
        Named {
            with_its_value: valued.len(),
            filled_in_place: filled.len(),
        }
    }

    fn assert_filled(body: &str, expected: usize) {
        let named = named_in(body);
        assert_eq!(named.filled_in_place, expected, "{body}: {named:?}");
    }

    #[test]
    fn test_fill_in_place_names_every_owed_kind_behind_a_pin() {
        assert_filled("return both(held.view(), make(2));", 1);
        assert_filled("return with_count(held.view(), counted(2));", 1);
        assert_filled("return with_row(held.view(), row(2));", 1);
    }

    #[test]
    fn test_fill_in_place_names_each_argument_behind_the_same_pin() {
        assert_filled("return three(held.view(), make(2), make(3));", 2);
    }

    /// Nothing pins the order before the first argument, so it moves as before.
    #[test]
    fn test_fill_in_place_leaves_an_argument_ahead_of_the_pin_to_the_lift() {
        let named = named_in("return three(make(2), held.view(), make(3));");
        assert_eq!(
            named,
            Named {
                with_its_value: 1,
                filled_in_place: 1
            }
        );
    }

    /// The argument of the inner call is named inside the block that fills the
    /// outer name, behind a pin of its own.
    #[test]
    fn test_fill_in_place_reaches_a_pin_inside_a_filled_argument() {
        assert_filled(
            "return beside(held.spot(), relay_beside(held.spot(), make(2)));",
            2,
        );
    }

    /// The inner argument is released before the outer call runs, so the outer look is
    /// named first and pins nothing. The inner look still pins the object made after it.
    #[test]
    fn test_fill_in_place_moves_an_argument_past_a_look_that_is_named() {
        let named = named_in("return both(held.view(), relay(held.view(), make(2)));");
        assert_eq!(
            named,
            Named {
                with_its_value: 2,
                filled_in_place: 1
            }
        );
    }

    #[test]
    fn test_fill_in_place_follows_a_value_that_runs_on_one_path_or_on_each_turn() {
        assert_filled("return n > 0 ? both(held.view(), make(2)) : 0;", 1);
        assert_filled(
            "var k : i64 = 0; while (both(held.view(), make(k)) < n) { k = k + 1; } return k;",
            1,
        );
    }

    /// The frame would hold an object nothing keeps; a name released by its type
    /// asks for one on the heap.
    #[test]
    fn test_fill_in_place_builds_the_object_of_its_name_on_the_heap() {
        let bodies = [
            "return both(held.view(), new Node(2));",
            "return both(held.view(), n > 1 ? new Node(2) : new Node(3));",
            "var k : i64 = 0; while (both(held.view(), new Node(k)) < n) { k = k + 1; } return k;",
        ];
        for body in bodies {
            assert_filled(body, 1);
            let source = format!("{MAKERS}fn caller(held : Held, n : i64) : i64 {{ {body} }}\n");
            let program = tests::analyze_code_uninlined(&source);
            assert_eq!(
                objects_in_frame(tests::user_fn(&program, "caller")),
                0,
                "{body}"
            );
        }
    }

    /// How many objects `f` builds in its frame.
    fn objects_in_frame(f: &HirFunction) -> usize {
        struct Frame {
            objects: usize,
        }
        impl HirVisit for Frame {
            fn visit_expr(&mut self, e: &HirExpr) {
                self.objects += usize::from(matches!(e.kind, HirExprKind::StackAlloc(_)));
                walk_hir_expr(self, e);
            }
        }
        let mut frame = Frame { objects: 0 };
        walk_hir_function(&mut frame, f);
        frame.objects
    }

    /// The callee releases it: a second name would release it twice.
    #[test]
    fn test_fill_in_place_leaves_an_argument_the_callee_takes() {
        assert_filled("return keep(held.view(), make(2));", 0);
    }

    /// Both views have an owner.
    #[test]
    fn test_fill_in_place_leaves_a_view_behind_a_view() {
        assert_filled("return both(held.view(), held.view());", 0);
    }

    /// A struct is its own storage, so its name cannot wait at null.
    #[test]
    fn test_fill_in_place_declines_a_struct_value() {
        assert_filled("return with_pack(held.view(), pack(2));", 0);
    }

    /// A lent view beside an argument pins nothing that needs a name.
    #[test]
    fn test_fill_in_place_a_lent_argument_beside_a_pin_names_nothing() {
        assert_filled("return both(held.view(), held.view());", 0);
        assert_filled("return both(held.view(), make(2));", 1);
    }

    /// Ahead of the pin the argument is built where the call reads it, with a value.
    #[test]
    fn test_fill_in_place_argument_ahead_of_a_pinned_lent_view_is_valued() {
        let named = named_in("return both(make(2), held.view());");
        assert_eq!(
            named,
            Named {
                with_its_value: 1,
                filled_in_place: 0
            }
        );
    }

    /// Each call is pinned by its own view, so each one fills its own name.
    #[test]
    fn test_fill_in_place_each_call_behind_its_own_pin_fills_one_name() {
        assert_filled(
            "return both(held.view(), make(2)) + both(held.view(), make(3));",
            2,
        );
    }
}
