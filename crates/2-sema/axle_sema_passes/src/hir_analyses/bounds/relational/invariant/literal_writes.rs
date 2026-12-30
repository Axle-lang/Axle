//! Edges a method keeps without being modelled: the field is only ever given an
//! integer literal the edge already admits.
//!
//! The verifier drops every edge naming a field an unmodellable method rebinds,
//! because it cannot follow the body to the exit. A method that resets a counter
//! (`self.count = 0;`) beside a construct the CFG refuses is still harmless to a
//! *ceiling* on that counter, and the proof needs no control flow at all: the
//! stored value is a constant, so wherever the store sits the field holds either
//! its entry value or that constant.
//!
//! Entry: a method body and the fields it rebinds. Exit: [`LiteralStores`], the
//! fields whose every write is a literal, or `None` when the body can write a
//! field behind the scan's back (a call receiving `self`, a lambda, an address
//! taken). Which way it errs: a write it cannot classify removes the field from
//! the answer, so the edge is dropped as before.

use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::{LocalId, ParamId};
use axle_hir_core::positions::FieldIndex;

use axle_hir::expr::{Binding, ExprWrite, HirExpr, HirExprKind, HirLValue};
use axle_hir::stmt::HirBlock;
use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};

use super::InvEdge;
use crate::hir_analyses::relational::domain::terms::Term;
use crate::hir_analyses::relational::graph::extract::{is_self_or_alias, self_alias_locals};
use crate::hir_analyses::relational::graph::field_barrier::body_has_field_barrier;

/// The extremes of the literals a field is given in one body.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct StoredRange {
    lowest: i128,
    highest: i128,
}

impl StoredRange {
    fn including(self, value: i128) -> Self {
        Self {
            lowest: self.lowest.min(value),
            highest: self.highest.max(value),
        }
    }
}

/// Fields whose every write in a body stores an integer literal, with the range
/// of those literals.
#[derive(Debug, Default)]
pub(crate) struct LiteralStores {
    ranges: HashMap<FieldIndex, StoredRange>,
    /// The fields the invariant names *and* the body rebinds, literal or not —
    /// `rebound` arrives already scoped to the named fields. An array field in it
    /// has a length the literal stores say nothing about.
    written: HashSet<FieldIndex>,
}

impl LiteralStores {
    /// `true` when every execution of the body leaves `edge` holding, given that
    /// it held on entry.
    ///
    /// Three shapes qualify, all over a field written only with literals:
    /// a ceiling `f - Zero <= c`, a floor `Zero - f <= c`, and a ceiling on a
    /// counter against an array length `f - FieldLen(g) <= c` with `c >= 0` — a
    /// length is never negative, so a literal at or under `c` stays under
    /// `c + length`. The array side must not be rebound by the body at all. A relation to
    /// another counter would need that counter's value after the store, which a
    /// literal store does not tell, so it never qualifies.
    pub(crate) fn preserves(&self, edge: InvEdge) -> bool {
        let (hi, lo, c) = edge;
        match (hi, lo) {
            (Term::Field(f), Term::Zero) => self.range(f).is_some_and(|r| r.highest <= c),
            (Term::Zero, Term::Field(f)) => self
                .range(f)
                .zip(c.checked_neg())
                .is_some_and(|(r, floor)| r.lowest >= floor),
            (Term::Field(f), Term::FieldLen(g)) => {
                c >= 0
                    && !self.written.contains(&g)
                    && self.range(f).is_some_and(|r| r.highest <= c)
            }
            _ => false,
        }
    }

    fn range(&self, field: FieldIndex) -> Option<StoredRange> {
        self.ranges.get(&field).copied()
    }
}

/// The literal-only fields among `rebound` in `body`, or `None` when the body
/// holds a [field barrier](body_has_field_barrier): a callee, closure or pointer
/// may then write any field, and no store the scan sees is the whole story.
pub(crate) fn literal_stores(
    body: &HirBlock,
    rebound: &HashSet<FieldIndex>,
    recv: Option<ParamId>,
) -> Option<LiteralStores> {
    if body_has_field_barrier(body, recv) {
        return None;
    }
    let aliases = self_alias_locals(body, recv);
    let mut scan = Scan {
        fields: rebound,
        aliases: &aliases,
        recv,
        seen: HashMap::new(),
    };
    for stmt in &body.stmts {
        walk_hir_stmt(&mut scan, stmt);
    }
    // The tail expression holds the method's last statement.
    if let Some(result) = &body.result {
        scan.visit_expr(result);
    }
    let ranges = scan
        .seen
        .into_iter()
        .filter_map(|(field, stored)| match stored {
            Stored::Literals(range) => Some((field, range)),
            Stored::Other => None,
        })
        .collect();
    Some(LiteralStores {
        ranges,
        // Owned copy: the caller's set is rebuilt per fixpoint round.
        written: rebound.clone(),
    })
}

/// What one body has been seen to store into a field.
#[derive(Debug, Clone, Copy)]
enum Stored {
    Literals(StoredRange),
    /// A write that is not a literal store; no later literal revives the field.
    Other,
}

/// One walk over a body.
struct Scan<'a> {
    fields: &'a HashSet<FieldIndex>,
    aliases: &'a HashSet<LocalId>,
    recv: Option<ParamId>,
    seen: HashMap<FieldIndex, Stored>,
}

impl Scan<'_> {
    fn record(&mut self, field: FieldIndex, literal: Option<i128>) {
        let next = match (self.seen.get(&field).copied(), literal) {
            (Some(Stored::Other), _) | (_, None) => Stored::Other,
            (Some(Stored::Literals(range)), Some(value)) => {
                Stored::Literals(range.including(value))
            }
            (None, Some(value)) => Stored::Literals(StoredRange {
                lowest: value,
                highest: value,
            }),
        };
        self.seen.insert(field, next);
    }
}

/// The integer literal a field-assigning expression stores, when the field
/// holds exactly that value.
///
/// `op=` and `++` are not literal stores. A literal outside the field's window
/// is stored wrapped, so the range arithmetic would describe a value the field
/// never holds; an expression typed by no integer kind has no window to check
/// against. Both are refused as "not a literal store".
fn stored_literal(e: &HirExpr) -> Option<i128> {
    let HirExprKind::Assign(a) = &e.kind else {
        return None;
    };
    let kind = e.ty.int_kind()?;
    a.value.as_int_literal().filter(|v| kind.contains(*v))
}

impl HirVisit for Scan<'_> {
    fn visit_expr(&mut self, e: &HirExpr) {
        // Same receiver test as `rebound_fields`: a bare binding may be an
        // unseen alias or another instance whose invariant is assumed too.
        if let Some(ExprWrite::Place(HirLValue::Field {
            receiver, index, ..
        })) = e.kind.write()
        {
            if self.fields.contains(index)
                && (is_self_or_alias(receiver, self.aliases, self.recv)
                    || Binding::named_by(receiver).is_some())
            {
                self.record(*index, stored_literal(e));
            }
        }
        walk_hir_expr(self, e);
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, LocalId};
    use axle_hir_core::ty::HirType;

    use axle_hir::expr::HirAssignExpr;
    use axle_hir::program::{HirProgram, HirTypeDef};

    use super::*;
    use crate::hir_analyses::relational::container::grow::grow_helpers;
    use crate::hir_analyses::relational::invariant::class_invariants;
    use crate::hir_analyses::relational::methods::MethodTable;
    use crate::tests::analyze_code;

    /// `items` is field 0 and `n` field 1. `reset` holds a `try`, a construct
    /// the relational CFG refuses on principle, so the solver cannot model the
    /// method and the literal-store rule in this module decides it; `BODY` is
    /// spliced into the loop the `try` guards.
    ///
    /// The refusal must come from a construct the **analyses** see: a `defer`
    /// cannot stand in, because `drop_insertion` takes its body over and drops
    /// the statement before the analyses run, leaving only the modelled
    /// `do`/`while`.
    const CLASS: &str = r#"
class Stack {
    items : i32[];
    n : i32;
    Stack() {
        self.items = new i32[64];
        self.n = 0;
    }
    pub fn touch(mut self) : void {
        var j : i32 = 0;
        while (j < 2) {
            self.items[j] = 1;
            j++;
        }
    }
    pub fn reset(mut self, v : i32) : void {
        try {
            var k : i32 = 0;
            do {
                k++;
                BODY
            } while (k < 3);
        } catch e : RuntimeException {
        }
    }
}
fn main() : i32 {
    var s : Stack = new Stack();
    s.reset(1);
    return 0;
}
"#;

    fn hir(source: &str) -> HirProgram {
        analyze_code(source).expect("analyze")
    }

    /// Whether the verified invariant keeps `n <= items.length` for `CLASS`
    /// with `body` as the work `reset` does in its loop.
    ///
    /// Asked of `Stack`, never of every class the program holds: the stdlib's own
    /// classes carry verified invariants too, so a whole-table query answers `true`
    /// whatever the fixture does.
    fn keeps_counter_under_length(body: &str) -> bool {
        let program = hir(&CLASS.replace("BODY", body));
        let helpers = grow_helpers(&program);
        let table = MethodTable::build(&program);
        let stack = program
            .types
            .iter()
            .find_map(|(id, def)| match def {
                HirTypeDef::Class { name, .. } if name == "Stack" => Some(*id),
                _ => None,
            })
            .expect("the fixture declares `Stack`");
        class_invariants(&program, &helpers, &table)
            .0
            .get(&stack)
            .into_iter()
            .flatten()
            .any(|&(hi, lo, c)| {
                hi == Term::Field(FieldIndex::new(1))
                    && lo == Term::FieldLen(FieldIndex::new(0))
                    && c == 0
            })
    }

    fn stores(field: u32, lowest: i128, highest: i128, written: &[FieldIndex]) -> LiteralStores {
        LiteralStores {
            ranges: HashMap::from([(FieldIndex::new(field), StoredRange { lowest, highest })]),
            written: written.iter().copied().collect(),
        }
    }

    #[test]
    fn test_literal_reset_in_unmodellable_method_keeps_the_counter_ceiling() {
        assert!(
            keeps_counter_under_length("self.n = 0;"),
            "a reset to zero cannot push `n` over `items.length`, whatever the loop does"
        );
    }

    #[test]
    fn test_literal_above_the_ceiling_drops_the_counter_ceiling() {
        assert!(
            !keeps_counter_under_length("self.n = 5;"),
            "a store of 5 is above the edge's ceiling of 0, so the relation is not preserved"
        );
    }

    #[test]
    fn test_increment_in_unmodellable_method_drops_the_counter_ceiling() {
        assert!(!keeps_counter_under_length("self.n++;"));
    }

    #[test]
    fn test_non_literal_store_in_unmodellable_method_drops_the_counter_ceiling() {
        assert!(!keeps_counter_under_length("self.n = v;"));
        assert!(!keeps_counter_under_length("self.n = self.n + 5;"));
    }

    #[test]
    fn test_one_non_literal_store_poisons_the_literal_ones() {
        assert!(!keeps_counter_under_length("self.n = 0; self.n = v;"));
    }

    #[test]
    fn test_call_receiving_self_drops_the_counter_ceiling() {
        assert!(
            !keeps_counter_under_length("self.n = 0; self.touch();"),
            "a callee given `self` may write any field, so the literal store is not the whole story"
        );
    }

    /// `<local> = <value>` typed as the assignment's target `ty`.
    fn store_of(ty: HirType, value: i128) -> HirExpr {
        let literal = HirExpr::new(
            HirNodeId::new(1),
            Span::dummy(),
            ty.clone(),
            HirExprKind::IntLiteral(value),
        );
        HirExpr::new(
            HirNodeId::new(2),
            Span::dummy(),
            ty,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Local(LocalId::new(0)),
                value: Box::new(literal),
            }),
        )
    }

    #[test]
    fn test_stored_literal_inside_the_field_window_is_a_literal_store() {
        assert_eq!(stored_literal(&store_of(HirType::U8, 255)), Some(255));
        assert_eq!(stored_literal(&store_of(HirType::I8, -128)), Some(-128));
        assert_eq!(stored_literal(&store_of(HirType::I8, 127)), Some(127));
        let top = i128::from(u64::MAX);
        assert_eq!(stored_literal(&store_of(HirType::U64, top)), Some(top));
    }

    #[test]
    fn test_stored_literal_outside_the_field_window_is_refused() {
        assert_eq!(
            stored_literal(&store_of(HirType::I8, 200)),
            None,
            "i8 wraps 200"
        );
        assert_eq!(
            stored_literal(&store_of(HirType::U8, -1)),
            None,
            "u8 wraps -1"
        );
        assert_eq!(stored_literal(&store_of(HirType::U8, 256)), None);
        let past_i64 = i128::from(i64::MAX) + 1;
        assert_eq!(
            stored_literal(&store_of(HirType::I32, i64::MAX.into())),
            None
        );
        assert_eq!(stored_literal(&store_of(HirType::I64, past_i64)), None);
    }

    #[test]
    fn test_stored_literal_of_a_non_integer_target_is_refused() {
        assert_eq!(stored_literal(&store_of(HirType::Bool, 1)), None);
    }

    #[test]
    fn test_out_of_window_literal_poisons_the_in_window_ones() {
        let fields = HashSet::from([FieldIndex::new(1)]);
        let aliases = HashSet::new();
        let mut scan = Scan {
            fields: &fields,
            aliases: &aliases,
            recv: None,
            seen: HashMap::new(),
        };
        scan.record(
            FieldIndex::new(1),
            stored_literal(&store_of(HirType::U8, 0)),
        );
        scan.record(
            FieldIndex::new(1),
            stored_literal(&store_of(HirType::U8, 300)),
        );
        assert!(matches!(
            scan.seen.get(&FieldIndex::new(1)),
            Some(Stored::Other)
        ));
    }

    #[test]
    fn test_preserves_a_floor_of_the_most_negative_integer_does_not_overflow() {
        let s = stores(1, 0, 0, &[FieldIndex::new(1)]);
        assert!(!s.preserves((Term::Zero, Term::Field(FieldIndex::new(1)), i128::MIN)));
    }

    #[test]
    fn test_preserves_ceiling_and_floor_against_zero() {
        let s = stores(1, 0, 3, &[FieldIndex::new(1)]);
        assert!(s.preserves((Term::Field(FieldIndex::new(1)), Term::Zero, 3)));
        assert!(!s.preserves((Term::Field(FieldIndex::new(1)), Term::Zero, 2)));
        assert!(s.preserves((Term::Zero, Term::Field(FieldIndex::new(1)), 0)));
        assert!(!s.preserves((Term::Zero, Term::Field(FieldIndex::new(1)), -1)));
    }

    #[test]
    fn test_preserves_counter_against_length_needs_a_non_negative_ceiling() {
        let s = stores(1, 0, 0, &[FieldIndex::new(1)]);
        assert!(s.preserves((
            Term::Field(FieldIndex::new(1)),
            Term::FieldLen(FieldIndex::new(0)),
            0
        )));
        assert!(!s.preserves((
            Term::Field(FieldIndex::new(1)),
            Term::FieldLen(FieldIndex::new(0)),
            -1
        )));
    }

    #[test]
    fn test_preserves_refuses_a_length_whose_array_the_body_rebinds() {
        let s = stores(1, 0, 0, &[FieldIndex::new(0), FieldIndex::new(1)]);
        assert!(!s.preserves((
            Term::Field(FieldIndex::new(1)),
            Term::FieldLen(FieldIndex::new(0)),
            0
        )));
    }

    #[test]
    fn test_preserves_refuses_relations_to_another_counter_or_a_length_floor() {
        let s = stores(1, 0, 0, &[FieldIndex::new(1), FieldIndex::new(2)]);
        assert!(!s.preserves((
            Term::Field(FieldIndex::new(1)),
            Term::Field(FieldIndex::new(2)),
            0
        )));
        assert!(!s.preserves((
            Term::FieldLen(FieldIndex::new(0)),
            Term::Field(FieldIndex::new(1)),
            0
        )));
        assert!(!s.preserves((Term::Field(FieldIndex::new(3)), Term::Zero, 0)));
    }
}
