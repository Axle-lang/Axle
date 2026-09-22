//! Premise 1 — every write is seen.
//!
//! The scan walks every function in the program, not the owning class's
//! methods, so a sibling class's `other.rows = …` counts, and it reads the
//! lambda table beside the function table, because an expression names a lambda
//! body only by its id.
//!
//! Only one write shape can carry a count: a plain `self.f = <allocation>`.
//! Every other route into a field's slot disqualifies it —
//!
//!   * an `op=`, an `++`, or any `HirLValue` variant added later, all of which
//!     reach [`Scan::visit_lvalue`];
//!   * `&self.f`, whose aliased pointer stores out of sight of a direct-store
//!     scan;
//!   * a struct literal, which initialises fields without an `HirLValue`.
//!
//! This is the channel model `relational::external_write` already relies on for
//! class invariants.
//!
//! Entry: the seeded candidate map. Exit: the fields whose every write agreed
//! on one compile-time count.

use std::collections::HashMap;

use axle_hir::visitor::{walk_hir_expr, walk_hir_lvalue, HirVisit};
use axle_hir::{HirExpr, HirExprKind, HirGlobal, HirLValue, HirProgram};

use super::candidates::candidates;
use super::count::allocation_count;
use super::FieldKey;

/// What the scan has learnt about one candidate field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Count {
    /// No assignment seen yet.
    Unseen,
    /// Every assignment so far allocated exactly this many elements.
    Const(u64),
    /// A write this pass cannot read a count from, or two writes that disagree.
    Disqualified,
}

impl Count {
    /// Fold one observed write in. Absorbing: [`Count::Disqualified`] is a
    /// fixed point, so no later write can restore a field the scan gave up on.
    fn observe(self, seen: Option<u64>) -> Count {
        match (self, seen) {
            (Count::Disqualified, _) | (_, None) => Count::Disqualified,
            (Count::Unseen, Some(n)) => Count::Const(n),
            (Count::Const(a), Some(n)) if a == n => Count::Const(a),
            (Count::Const(_), Some(_)) => Count::Disqualified,
        }
    }
}

/// The fields whose element count is the same compile-time constant at every
/// write in the program.
pub(super) fn qualified_fields(program: &HirProgram) -> HashMap<FieldKey, u64> {
    let mut counts = candidates(program);
    if counts.is_empty() {
        return HashMap::new();
    }
    let mut scan = Scan {
        counts: &mut counts,
        globals: &program.globals,
    };
    // Every function, including the native ones: a native body is empty, and
    // reading the whole table is what makes "no write was missed" a property of
    // the loop rather than of the filter it uses. The lambda bodies are a
    // second table, reached from an expression only by their id, so a walk of
    // the functions alone would not see a store inside one.
    for f in program.functions.iter() {
        scan.visit_block(&f.body);
    }
    for l in program.lambdas.iter() {
        scan.visit_block(&l.body);
    }
    counts
        .into_iter()
        .filter_map(|(k, c)| match c {
            Count::Const(n) => Some((k, n)),
            _ => None,
        })
        .collect()
}

/// The whole-program write scan. Every candidate field starts trusted and is
/// dropped by the first write the scan cannot read a constant count from.
struct Scan<'a> {
    counts: &'a mut HashMap<FieldKey, Count>,
    /// The program's global table — a count is routinely spelled as a named
    /// constant (`malloc<T>(CAP as i64)`), and a global's initialiser is a
    /// `HirConstValue` by construction.
    globals: &'a [HirGlobal],
}

impl Scan<'_> {
    fn disqualify(&mut self, key: FieldKey) {
        if let Some(slot) = self.counts.get_mut(&key) {
            *slot = Count::Disqualified;
        }
    }

    fn observe(&mut self, key: FieldKey, seen: Option<u64>) {
        if let Some(slot) = self.counts.get_mut(&key) {
            *slot = slot.observe(seen);
        }
    }

    /// Drop every candidate field of `class` — the answer for a write shape
    /// that reaches a field without naming which one.
    fn disqualify_class(&mut self, class: axle_hir::TypeId) {
        let keys: Vec<FieldKey> = self
            .counts
            .keys()
            .filter(|k| k.origin == class)
            .copied()
            .collect();
        for k in keys {
            self.disqualify(k);
        }
    }
}

impl HirVisit for Scan<'_> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        match &expr.kind {
            // The one write shape that can carry a count. The target is
            // consumed here and its receiver walked by hand, so it never
            // reaches `visit_lvalue` — which disqualifies everything it sees.
            HirExprKind::Assign(a) => {
                if let HirLValue::Field {
                    receiver,
                    index,
                    origin,
                    ..
                } = &a.target
                {
                    self.observe(
                        FieldKey {
                            origin: *origin,
                            index: *index,
                        },
                        allocation_count(self.globals, &a.value),
                    );
                    self.visit_expr(receiver);
                    self.visit_expr(&a.value);
                    return;
                }
            }
            // An aliased pointer stores through the field out of sight of a
            // direct-store scan. `SafeField` is the same address by another
            // spelling, so it disqualifies on the same terms.
            HirExprKind::AddrOf(inner) => {
                if let HirExprKind::Field(f) | HirExprKind::SafeField(f) = &inner.kind {
                    self.disqualify(FieldKey {
                        origin: f.origin,
                        index: f.index,
                    });
                }
            }
            // A struct literal initialises fields without an `HirLValue`.
            HirExprKind::StructInit(init) => self.disqualify_class(init.ty),
            _ => {}
        }
        walk_hir_expr(self, expr);
    }

    /// Every write shape other than the plain assignment handled above — an
    /// `op=`, an `++`, or a variant added later. Reaching here disqualifies,
    /// so a new way to store into a field costs an optimisation rather than
    /// the guard that optimisation removes.
    fn visit_lvalue(&mut self, lvalue: &HirLValue) {
        if let HirLValue::Field { index, origin, .. } = lvalue {
            self.disqualify(FieldKey {
                origin: *origin,
                index: *index,
            });
        }
        walk_hir_lvalue(self, lvalue);
    }
}
