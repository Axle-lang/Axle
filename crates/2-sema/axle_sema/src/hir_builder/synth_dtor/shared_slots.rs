//! Which `T[]` fields may hold an object that another owner's slot holds too.
//!
//! Pipeline role: run once over the whole program before the destructors are
//! synthesised, and read by [`super::plan`] (the destructor's element walk) and
//! by `drop_insertion`'s field plan (the release of a displaced array). Entry: a
//! complete [`HirProgram`] and its ownership facts. Exit: the `(type, field
//! index)` pairs whose per-slot walk would release an object twice.
//!
//! # Why the type cannot answer
//!
//! A destructor frees the buffer of a `T[]` field and, for an owned class, every
//! object its slots hold. That is one release per object only while the field is
//! the object's sole holder; `self.b[0] = self.a[0]` parks one pointer in two
//! fields, and both walks then run `__dtor` and `free` on it — in a program with
//! no `unsafe`. A slot's pointer is a run-time value, so no static claim can name
//! the second holder and the arity has to be proven about what the program
//! *stores* into the field.
//!
//! # The rule, and which way it errs
//!
//! A field is listed when any store into one of its elements writes something
//! other than a unique owner: an allocation made here, a `null`, a clean
//! single-owner temp, or an `own` / container-consumed parameter this store is the only reader of. A
//! listed field keeps its buffer release and abandons its objects. That is a leak,
//! measurable and memory-safe; the opposite error frees what another holder still
//! reads.
//!
//! A store that reaches the buffer through a local alias (`let a = self.items;
//! a[0] = x;`) names no field and is not seen here.

use std::collections::{HashMap, HashSet};

use axle_common::OwnershipKind;

use axle_hir::visitor::{walk_hir_expr, walk_hir_function, HirVisit};
use axle_hir::{ContainerMove, HirExpr, HirExprKind, HirLValue, HirProgram, TypeId};

use axle_hir_facts::ownership::reclaim::{clean_move_in_locals, is_safe_move_in};
use axle_hir_facts::ownership::retention::OwnershipFacts;
use axle_hir_facts::place::alias::peel_transparent;

/// A field key: the declaring type and the flattened field index — the
/// `HirFieldExpr` coordinates.
type FieldKey = (TypeId, u32);

/// What one element store put into a slot.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Wrote {
    /// An allocation, a `null` or a clean single-owner temp.
    Unique,
    /// A read of one of this function's `own` or container-consumed parameters:
    /// the caller gave the reference up, provided this store is its only reader.
    OwnParam(u32),
    /// Anything else — an element read, a borrowed parameter, a field, a call
    /// nothing proves.
    Shared,
}

/// The `T[]` fields of `program` some store fills with a value that is not a
/// unique owner.
pub(crate) fn fields_with_shared_slots(
    program: &HirProgram,
    ownership: &OwnershipFacts,
) -> HashSet<FieldKey> {
    let mut shared = HashSet::new();
    for f in program.iter_user_functions() {
        // A collection's instantiated mutator stores its element parameter by
        // contract: the call site hands over a sole owner (`container_acquire`),
        // and the carried body is not ownership-checked.
        if f.carried_body {
            continue;
        }
        let clean = clean_move_in_locals(f, ownership);
        let mut scan = Scan {
            clean: &clean,
            own_params: f
                .params
                .iter()
                .filter(|p| {
                    p.ownership == OwnershipKind::Owned
                        || p.container_move == ContainerMove::Consumes
                })
                .map(|p| p.id.0)
                .collect(),
            param_reads: HashMap::new(),
            stores: Vec::new(),
        };
        walk_hir_function(&mut scan, f);
        for (key, wrote) in &scan.stores {
            let unique = match wrote {
                Wrote::Unique => true,
                Wrote::OwnParam(id) => scan.param_reads.get(id).copied() == Some(1),
                Wrote::Shared => false,
            };
            if !unique {
                shared.insert(*key);
            }
        }
    }
    shared
}

/// One function's walk: every store into a field's element, and how many times
/// each parameter is read.
struct Scan<'a> {
    clean: &'a HashSet<u32>,
    own_params: HashSet<u32>,
    param_reads: HashMap<u32, usize>,
    stores: Vec<(FieldKey, Wrote)>,
}

impl Scan<'_> {
    fn classify(&self, value: &HirExpr) -> Wrote {
        let v = peel_transparent(value);
        if matches!(v.kind, HirExprKind::NullLiteral) || is_safe_move_in(v, self.clean) {
            return Wrote::Unique;
        }
        match &v.kind {
            HirExprKind::Param(id) if self.own_params.contains(&id.0) => Wrote::OwnParam(id.0),
            _ => Wrote::Shared,
        }
    }
}

impl HirVisit for Scan<'_> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        match &expr.kind {
            HirExprKind::Param(id) => *self.param_reads.entry(id.0).or_default() += 1,
            HirExprKind::Assign(assign) => {
                if let HirLValue::Index { receiver, .. } = &assign.target {
                    if let HirExprKind::Field(field) = &peel_transparent(receiver).kind {
                        let wrote = self.classify(&assign.value);
                        self.stores.push(((field.origin, field.index), wrote));
                    }
                }
            }
            _ => {}
        }
        walk_hir_expr(self, expr);
    }
}
