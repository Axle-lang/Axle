//! Premise 1 — every write is seen.
//!
//! The scan walks every function in the program, not the owning class's
//! methods, so a sibling class's `other.rows = …` counts, and it reads the
//! lambda table beside the function table, because an expression names a lambda
//! body only by its id.
//!
//! Only one write shape can carry a count: a plain `self.f = <allocation>`, or
//! `self.f = local` where the local was declared with one.
//! Every other route into a field's slot disqualifies it —
//!
//!   * an `op=`, an `++`, or any `HirLValue` variant added later, all of which
//!     reach [`Scan::visit_lvalue`];
//!   * `&self.f`, whose aliased pointer stores out of sight of a direct-store
//!     scan;
//!   * a struct literal, which initialises fields without an `HirLValue`.
//!
//! This is the channel model `relational::invariant::external_write` already relies on for
//! class invariants.
//!
//! Entry: the seeded candidate map. Exit: the fields whose every write agreed
//! on one compile-time count.

use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::TypeId;
use axle_hir_core::verdict::HirFunctionKind;

use axle_hir::expr::{HirExpr, HirExprKind, HirLValue};
use axle_hir::program::{HirGlobal, HirProgram};
use axle_hir::visitor::{walk_hir_expr, walk_hir_lvalue, HirVisit};

use super::candidates::candidates;
use super::constructors::{self, CtorSites};
use super::count::allocation_count;
use super::local_count::LocalCounts;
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
    // A constructor-parameter count is a claim about every **construction
    // site**, and a stdlib module sees only its own: a class it defines can be
    // built from another module with a different argument. The write side is
    // repaired by keying only a `Private` field, but a private field still has
    // a length decided by whoever constructs the object. So the parameter fold
    // is a whole-program claim and is withheld under a stdlib build; the
    // locally-computed counts it also folds stay available.
    let wanted: HashSet<TypeId> = counts.keys().map(|k| k.origin).collect();
    let constructors = if program.is_stdlib_build {
        HashMap::new()
    } else {
        constructors::collect(program, &wanted)
    };
    // Every function, including native ones: a native body is empty, and reading
    // the whole table makes "no write was missed" a property of the loop, not of
    // the filter. Lambda bodies are a second table, so a function walk alone misses them.
    for f in program.functions.iter() {
        // A count that reads a parameter is resolved only inside the class's own
        // constructor: a `ParamId` is per-function, so a method's parameter 1
        // and its constructor's parameter 1 are different bindings wearing one
        // number, and reading the constructor's construct sites for a method's
        // write would fold a runtime buffer to the constructor's constant.
        let current_ctor = match f.kind {
            HirFunctionKind::Constructor { class, .. } => Some(class),
            _ => None,
        };
        Scan {
            counts: &mut counts,
            globals: &program.globals,
            constructors: &constructors,
            current_ctor,
            locals: LocalCounts::of_function(&program.globals, f),
        }
        .visit_block(&f.body);
    }
    for l in program.lambdas.iter() {
        Scan {
            counts: &mut counts,
            globals: &program.globals,
            constructors: &constructors,
            current_ctor: None,
            locals: LocalCounts::of_lambda_body(&program.globals),
        }
        .visit_block(&l.body);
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
    /// constant (`new T[CAP as i64]`), and a global's initialiser is a
    /// `HirConstValue` by construction.
    globals: &'a [HirGlobal],
    /// What every class's construction sites say about its constructor's
    /// parameters. Consulted for a count that reads a parameter, and only while
    /// the walked body is that class's own constructor.
    constructors: &'a HashMap<TypeId, CtorSites>,
    /// The class whose constructor body is being walked, or `None` in a method,
    /// a free function or a lambda. The write's field `origin` must equal this
    /// before a parameter count is resolved — see [`qualified_fields`].
    current_ctor: Option<TypeId>,
    /// What the walked function's locals were declared with: a field assigned
    /// from a local has the count of the buffer that local was declared with.
    locals: LocalCounts<'a>,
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
    fn disqualify_class(&mut self, class: TypeId) {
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
                    let ctor = (self.current_ctor == Some(*origin))
                        .then(|| self.constructors.get(origin))
                        .flatten();
                    // The count is read before the mutable borrow `observe`
                    // needs: `ctor` and `globals` are borrows of `self`, and
                    // both must end first.
                    let seen = allocation_count(self.globals, ctor, &a.value)
                        .or_else(|| self.locals.of_value(&a.value));
                    self.observe(
                        FieldKey {
                            origin: *origin,
                            index: *index,
                        },
                        seen,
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
