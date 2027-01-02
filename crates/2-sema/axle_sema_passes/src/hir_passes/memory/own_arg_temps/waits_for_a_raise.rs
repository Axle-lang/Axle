//! A new object given to a constructor or put in a literal, while a later operand may
//! still raise.
//!
//! ```text
//! new Pair(made(1), number())
//!          ───┬───  ────┬───
//!             │         └─ raises: the constructor never runs
//!             └─ made, and nobody's yet
//!
//! let arg = made(1);
//! new Pair(arg, number())      the edge of `number()` releases `arg`
//! ```
//!
//! The constructor takes the object over when it runs, and a literal (an enum, a struct, a
//! tuple, an array) when it is built: `Slot::Full(made(1), number())`. Until then it is the
//! frame's, like the argument of a function, and it takes a name to be released by. When
//! nothing after it can raise, the object goes straight from its maker to its holder.
//!
//! Entry: the operands of one call, allocation, literal or `super(…)`. Exit: which of them
//! wait.

use std::collections::HashSet;

use axle_hir_core::ids::FunctionId;

use axle_hir::expr::{HirExpr, HirExprKind, StorageOrigin};
use axle_hir::program::HirProgram;
use axle_hir::query::Probe;
use axle_hir::stmt::HirStmt;

use axle_sema_facts::cfg::unwind;

use super::holds::HolderDuringUse;
use super::operand::{Operand, ReleasedBy};
use super::{ArgsOwner, Binder};

/// The functions of `program` a call to which never raises.
pub(super) fn quiet_functions(program: &HirProgram) -> HashSet<FunctionId> {
    program
        .function_ids_where(|function| !unwind::callee_may_raise(function))
        .collect()
}

impl Binder<'_> {
    /// Name the parts of `literal` that wait, with the declarations that keep the order. A
    /// literal none of whose parts waits or makes a text stays whole.
    pub(super) fn lift_parts(&mut self, literal: &mut HirExpr) -> Vec<HirStmt> {
        let parts = Self::parts_of(literal);
        let last_raise = self.last_that_may_raise(&parts);
        let waiting = &parts[..last_raise.unwrap_or(0)];
        let one_waits = waiting.iter().any(Self::is_kept_by_the_object_made);
        let one_makes_a_text = parts
            .iter()
            .any(|part| self.makes_an_unnamed_text(part.expr));
        if one_waits || one_makes_a_text {
            return self.lift_in_order(parts, HolderDuringUse::Stays);
        }
        self.name_inside_operands(literal);
        Vec::new()
    }

    /// The parts of `literal`, in the order they are evaluated.
    // Any other kind is no literal with parts.
    #[allow(clippy::wildcard_enum_match_arm)]
    fn parts_of(literal: &mut HirExpr) -> Vec<Operand<'_>> {
        let values: Vec<&mut HirExpr> = match &mut literal.kind {
            HirExprKind::EnumCtor { payload, .. } => payload.iter_mut().collect(),
            HirExprKind::TupleInit(values)
            | HirExprKind::ArrayInit(values)
            | HirExprKind::HeapArrayInit {
                elements: values, ..
            } => values.iter_mut().collect(),
            HirExprKind::StructInit(init) => init
                .fields
                .iter_mut()
                .map(|field| &mut field.value)
                .collect(),
            _ => Vec::new(),
        };
        values.into_iter().map(Operand::part).collect()
    }

    /// The position of the last of `operands` whose evaluation may raise.
    pub(super) fn last_that_may_raise(&self, operands: &[Operand<'_>]) -> Option<usize> {
        operands
            .iter()
            .rposition(|operand| self.may_raise(operand.expr))
    }

    fn may_raise(&self, value: &HirExpr) -> bool {
        let known = self.known;
        value.any_expr(|node| {
            let may_raise = |callee| !known.quiet.contains(&callee);
            Probe::found_when(unwind::raises_through(known.facts, node, may_raise))
        })
    }

    /// Whether `operand` is an object of the heap just made, which the constructor it is
    /// given to keeps, or the literal it is a part of. One the frame or the arena gives
    /// back needs no release.
    pub(super) fn is_kept_by_the_object_made(operand: &Operand<'_>) -> bool {
        let is_new = matches!(
            operand.expr.peel_casts().storage_origin(),
            StorageOrigin::Object(_) | StorageOrigin::Call(_)
        );
        let is_kept = operand.handed_to == Some(ArgsOwner::Constructor)
            || operand.released_by == ReleasedBy::Callee;
        is_new && is_kept && operand.expr.ty.is_heap_owned_object()
    }
}

#[cfg(test)]
mod tests {
    use axle_hir_core::naming;

    use crate::tests::{self, user_fn};

    const SHAPES: &str = "class Node { pub v : i32; Node(v : i32) { self.v = v; } drop() {} }
class Pair { pub a : Node; pub k : i32; Pair(own a : Node, k : i32) { self.a = a; self.k = k; } }
class Twin { pub a : Node; pub b : Node; Twin(own a : Node, own b : Node) { self.a = a; self.b = b; } }
struct Pack { a : Node; k : i32; }
enum Slot { Full(Node, i32), Both(Node, Node), Empty }
class Last { pub a : Node; Last(k : i32, own a : Node) { self.a = a; } }
class Base { pub a : Node; Base(own a : Node, k : i32) { self.a = a; } }
@inline(never)
fn made(v : i32) : Node { return new Node(v); }
@inline(never)
fn calm(v : i32) : i32 { return v + 1; }
@inline(never)
fn number(v : i32) : i32 !Exception { if (v > 3) { throw Exception(\"m\"); } return v; }
@inline(never)
fn risky(v : i32) : Node !Exception { return new Node(number(v)); }
";

    /// How many arguments `function` names, `source` standing beside [`SHAPES`].
    fn arguments_named_in(source: &str, function: &str) -> usize {
        let program = tests::analyze_code_uninlined(&format!("{SHAPES}{source}"));
        user_fn(&program, function)
            .locals
            .iter()
            .filter(|local| local.name.starts_with(naming::OWN_ARGUMENT_TEMP_PREFIX))
            .count()
    }

    fn named_by_job(body: &str) -> usize {
        let job = format!("fn job(n : i32) : i32 !Exception {{ {body} }}");
        arguments_named_in(&job, "job")
    }

    #[test]
    fn test_kept_object_ahead_of_an_argument_that_raises_is_named() {
        let bodies = [
            "let p = new Pair(made(1), number(n)); return p.k;",
            "let p = new Pair(made(1), 2 + number(n)); return p.k;",
            "let p = new Pair(made(1), n > 2 ? number(n) : 4); return p.k;",
            "let p = new Twin(made(1), risky(n)); return p.b.v;",
        ];
        for body in bodies {
            assert_eq!(named_by_job(body), 1, "{body}");
        }
    }

    #[test]
    fn test_part_of_a_literal_ahead_of_one_that_raises_is_named() {
        let bodies = [
            "let e = Slot::Full(made(1), number(n)); return n;",
            "let e = Slot::Full(new Node(1), number(n)); return n;",
            "let e = Slot::Both(made(1), risky(n)); return n;",
            "let p = Pack { a: made(1), k: number(n) }; return p.k;",
            "let t = (made(1), number(n)); return t.1;",
            "let t = (n, made(1), number(n)); return t.2;",
            "let t = (made(1), Slot::Full(made(2), n), number(n)); return t.2;",
        ];
        for body in bodies {
            assert_eq!(named_by_job(body), 1, "{body}");
        }
        let nested = "let t = (made(1), Slot::Full(made(2), number(n))); return n;";
        assert_eq!(named_by_job(nested), 2);
    }

    #[test]
    fn test_part_of_a_literal_nothing_raises_after_stays_in_it() {
        let bodies = [
            "let e = Slot::Full(made(1), calm(n)); return n;",
            "let e = Slot::Both(made(1), made(2)); return n;",
            "let p = Pack { a: made(1), k: n }; return p.k;",
            "let t = (number(n), made(1)); return t.0;",
        ];
        for body in bodies {
            assert_eq!(named_by_job(body), 0, "{body}");
        }
    }

    /// The constructor takes over at once what nothing separates from it.
    #[test]
    fn test_kept_object_nothing_raises_after_goes_straight_to_the_constructor() {
        let bodies = [
            "let p = new Pair(made(1), n); return p.k;",
            "let p = new Pair(made(1), calm(n)); return p.k;",
            "let p = new Twin(made(1), made(2)); return p.b.v;",
            "let p = new Last(number(n), made(1)); return p.a.v;",
        ];
        for body in bodies {
            assert_eq!(named_by_job(body), 0, "{body}");
        }
    }

    /// The object made inside the second argument waits for nothing of its own.
    #[test]
    fn test_kept_objects_of_nested_constructions_are_named_where_they_wait() {
        let body = "let p = new Twin(new Node(1), new Node(new Pair(made(2), number(n)).k)); return p.b.v;";
        assert_eq!(named_by_job(body), 3);
    }

    #[test]
    fn test_kept_object_given_to_super_waits_like_any_other() {
        let source = "class Derived extends Base { Derived(n : i32) ! Exception { super(made(1), number(n)); } }";
        assert_eq!(arguments_named_in(source, "Derived::__ctor"), 1);
    }

    /// A part a raise comes before waits for nothing: the raise is never reached.
    #[test]
    fn test_part_of_a_literal_raising_before_the_object_waits_for_nothing() {
        assert_eq!(
            named_by_job("let e = Slot::Both(risky(n), made(2)); return n;"),
            0
        );
        assert_eq!(
            named_by_job("let e = Slot::Both(made(1), risky(n)); return n;"),
            1
        );
    }

    /// Every part ahead of the last raise waits, and each object is named.
    #[test]
    fn test_parts_of_a_tuple_ahead_of_its_last_raise_are_each_named() {
        assert_eq!(
            named_by_job("let t = (made(1), made(2), number(n)); return t.2;"),
            2
        );
    }

    /// A part after the last raise is built with nothing left to wait for.
    #[test]
    fn test_part_of_a_tuple_after_its_last_raise_is_not_named() {
        assert_eq!(
            named_by_job("let t = (made(1), number(n), made(2)); return t.1;"),
            1
        );
    }

    /// A raise nested in an operand of the argument counts as the raise.
    #[test]
    fn test_kept_object_ahead_of_a_raise_nested_in_a_sum_is_named() {
        let body = "let p = new Pair(made(1), number(n) + number(n + 1)); return p.k;";
        assert_eq!(named_by_job(body), 1);
    }

    /// A superclass constructor that nothing raises in does not make the object wait.
    #[test]
    fn test_kept_object_given_to_super_with_nothing_raising_is_not_named() {
        let source = "class Derived extends Base { Derived(n : i32) { super(made(1), calm(n)); } }";
        assert_eq!(arguments_named_in(source, "Derived::__ctor"), 0);
        let raising = "class Derived extends Base { Derived(n : i32) ! Exception { super(made(1), number(n)); } }";
        assert_eq!(arguments_named_in(raising, "Derived::__ctor"), 1);
    }
}
